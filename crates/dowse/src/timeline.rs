//! 零关键词近期文件时间线与最新截图离线 OCR 快速浏览。
//!
//! 允许 AI Agent 在**完全不猜搜索关键词**的前提下，按修改时间窗口（`since` / `until`）、
//! 索引种类（`"image"` 截图图片 vs `"text"` 文档/代码/PDF/Office）、扩展名分组或目录前缀，
//! 直接走 Tantivy `mtime` fast-field 倒序扫描最近修改/保存的文件，并顺手带出正文或截图离线 OCR
//! 文字的开头摘录（如「看看我刚截的报错图」「总结我这周改过的所有文档和表格」）。

use std::ops::Bound;

use anyhow::{Result, bail};
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{AllQuery, BooleanQuery, Occur, Query, RangeQuery, TermQuery};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::{DocAddress, Order, TantivyDocument, Term};

use crate::Searcher;

/// [`Searcher::recent_files`] 的时间线筛选与分页选项。
#[derive(Debug, Clone)]
pub struct RecentFilesOptions<'a> {
    /// 修改时间下界（闭区间 `mtime >= since_unix_ms`，Unix 毫秒时间戳）。
    pub since_unix_ms: Option<i64>,
    /// 修改时间上界（闭区间 `mtime <= until_unix_ms`，Unix 毫秒时间戳）。
    pub until_unix_ms: Option<i64>,
    /// 限定扩展名列表（不含点，大小写不敏感）；`None` 或空切片表示不按扩展名过滤。
    pub ext_group: Option<&'a [&'a str]>,
    /// 限定索引文档种类：`"image"`（截图/图片）、`"text"`（文档/代码/PDF/Office）、`"video"` 或 `"audio"`；
    /// `None` 或 `"all"` 表示不过滤种类。
    pub kind: Option<&'a str>,
    /// 限定在指定目录（含子目录）内部，严格遵守目录分隔符边界，防同前缀兄弟目录串味。
    pub path_prefix: Option<&'a str>,
    /// 单页最多返回条数（必须 `>= 1`）。
    pub limit: usize,
    /// 分页跳过前多少条记录。
    pub offset: usize,
    /// 提取已索引正文或截图离线 OCR 文字开头的字符数上限；传 `0` 表示不提取摘录。
    pub excerpt_chars: usize,
}

impl Default for RecentFilesOptions<'_> {
    fn default() -> Self {
        Self {
            since_unix_ms: None,
            until_unix_ms: None,
            ext_group: None,
            kind: None,
            path_prefix: None,
            limit: 15,
            offset: 0,
            excerpt_chars: 360,
        }
    }
}

/// 时间线检索返回的单条近期文件记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFileHit {
    /// 文件完整路径。
    pub path: String,
    /// 文件扩展名（不含点，小写），无扩展名时为空串。
    pub ext: String,
    /// 索引记录种类：`"text"`、`"image"`、`"video"` 或 `"audio"`。
    pub kind: String,
    /// 文件最后修改时间（Unix 毫秒时间戳）。
    pub mtime: i64,
    /// 文件体积（字节）。
    pub size: u64,
    /// 已索引正文或图片离线 OCR 文本的开头干净摘录（`\x0C` 已归一化为换行并裁剪首尾空白）；
    /// 未请求摘录（`excerpt_chars == 0`）或存储正文为空（如空白文件、待 OCR 图片）时为 `None`。
    pub excerpt: Option<String>,
}

/// 一页按 `mtime` 从新到旧排列的近期文件时间线结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFilesPage {
    /// 当前页文件列表（按 `mtime` 降序）。
    pub hits: Vec<RecentFileHit>,
    /// 满足筛选条件的文件总数（不受 `limit` / `offset` 截断）。
    pub total: usize,
}

/// 从已索引 `content` 提取最多 `max_chars` 个 Unicode 字符的开头干净摘录：
/// 将 PDF `\x0C` 分页控制符替换为 `'\n'`，跳过前导空白并裁剪尾部空白；全空时返回 `None`。
fn extract_leading_excerpt(content: &str, max_chars: usize) -> Option<String> {
    if max_chars == 0 || content.is_empty() {
        return None;
    }
    let mut excerpt: String = content
        .chars()
        .map(|ch| if ch == '\x0C' { '\n' } else { ch })
        .skip_while(|ch| ch.is_whitespace())
        .take(max_chars)
        .collect();
    let trimmed_len = excerpt.trim_end().len();
    excerpt.truncate(trimmed_len);
    (!excerpt.is_empty()).then_some(excerpt)
}

impl Searcher {
    /// 零关键词按修改时间倒序浏览近期修改/保存的文件或最新截图（及离线 OCR 文字摘录）。
    ///
    /// 在 Tantivy 查询层一次性组合 `mtime` fast-field 范围过滤、`ext_group`、`kind`（`"text"` /
    /// `"image"`）与 `path_prefix` 精确目录边界过滤，并用 `(TopDocs::order_by_fast_field("mtime", Desc), Count)`
    /// 单趟同时拿到分页结果与精确匹配总数。
    pub fn recent_files(&self, opts: &RecentFilesOptions<'_>) -> Result<RecentFilesPage> {
        if opts.limit == 0 {
            bail!(crate::i18n::tr_str("limit 必须大于 0"));
        }
        if let (Some(since), Some(until)) = (opts.since_unix_ms, opts.until_unix_ms)
            && since > until
        {
            bail!(tr!("起始时间 ({since}) 不能晚于截止时间 ({until})"));
        }

        let mut musts: Vec<(Occur, Box<dyn Query>)> = Vec::new();

        if opts.since_unix_ms.is_some() || opts.until_unix_ms.is_some() {
            let lower = match opts.since_unix_ms {
                Some(ms) => Bound::Included(Term::from_field_i64(self.fields.mtime, ms)),
                None => Bound::Unbounded,
            };
            let upper = match opts.until_unix_ms {
                Some(ms) => Bound::Included(Term::from_field_i64(self.fields.mtime, ms)),
                None => Bound::Unbounded,
            };
            musts.push((Occur::Must, Box::new(RangeQuery::new(lower, upper))));
        }

        if let Some(exts) = opts.ext_group
            && let Some(ext_q) = self.build_ext_group_query(exts)
        {
            musts.push((Occur::Must, ext_q));
        }

        if let Some(raw_kind) = opts.kind {
            let normalized = raw_kind.trim().to_ascii_lowercase();
            match normalized.as_str() {
                "" | "all" => {}
                "text" | "image" | "video" | "audio" => {
                    let term = Term::from_field_text(self.fields.kind, &normalized);
                    musts.push((
                        Occur::Must,
                        Box::new(TermQuery::new(term, IndexRecordOption::Basic)),
                    ));
                }
                other => {
                    bail!(tr!(
                        "未知的 kind 值 \"{other}\"，只支持 \"image\" / \"text\" / \"video\" / \"audio\" / \"all\""
                    ))
                }
            }
        }

        if let Some(prefix) = opts.path_prefix {
            musts.push((Occur::Must, self.build_path_prefix_query(prefix)?));
        }

        let query: Box<dyn Query> = match musts.len() {
            0 => Box::new(AllQuery),
            1 => musts.pop().expect("刚判定长度为 1").1,
            _ => Box::new(BooleanQuery::new(musts)),
        };

        let searcher = self.reader.searcher();
        let (top_docs, total): (Vec<(Option<i64>, DocAddress)>, usize) = searcher.search(
            &query,
            &(
                TopDocs::with_limit(opts.limit)
                    .and_offset(opts.offset)
                    .order_by_fast_field::<i64>("mtime", Order::Desc),
                Count,
            ),
        )?;

        let mut hits = Vec::with_capacity(top_docs.len());
        for (fast_mtime, addr) in top_docs {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let path = doc
                .get_first(self.fields.path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let ext = doc
                .get_first(self.fields.ext)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let kind = doc
                .get_first(self.fields.kind)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let size = doc
                .get_first(self.fields.size)
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let mtime = doc
                .get_first(self.fields.mtime)
                .and_then(|v| v.as_i64())
                .or(fast_mtime)
                .unwrap_or(0);
            let content = doc
                .get_first(self.fields.content)
                .and_then(|v| v.as_str())
                .unwrap_or_default();

            let excerpt = extract_leading_excerpt(content, opts.excerpt_chars);
            hits.push(RecentFileHit {
                path,
                ext,
                kind,
                mtime,
                size,
                excerpt,
            });
        }

        Ok(RecentFilesPage { hits, total })
    }
}

#[cfg(test)]
mod tests {
    use tantivy::query::QueryParser;
    use tantivy::{Index, doc};

    use super::*;
    use crate::{build_schema, register_tokenizers};

    #[test]
    fn recent_files_orders_newest_first_filters_kind_ext_prefix_and_cleans_excerpts() -> Result<()>
    {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 20_000_000)?;

        let records = [
            (
                r"D:\work\proj\report.pdf",
                "report.pdf",
                "pdf",
                "text",
                1_700_000_100_000i64,
                2048u64,
                "  \x0C第一页季度营收综述\x0C第二页成本拆解  ",
            ),
            (
                r"D:\work\proj\notes.md",
                "notes.md",
                "md",
                "text",
                1_700_000_300_000i64,
                512u64,
                "# 本周架构评审纪要\n已完成多路 RRF 融合检索。",
            ),
            (
                r"D:\work\proj\shots\err_latest.png",
                "err_latest.png",
                "png",
                "image",
                1_700_000_500_000i64,
                98_304u64,
                "Error E0599: no method named `foo` found for struct `Bar`",
            ),
            (
                r"D:\work\proj\shots\pending_ocr.png",
                "pending_ocr.png",
                "png",
                "image",
                1_700_000_400_000i64,
                65_536u64,
                "   \n\x0C  ",
            ),
            (
                r"D:\work\proj_sibling\leak.md",
                "leak.md",
                "md",
                "text",
                1_700_000_600_000i64,
                128u64,
                "兄弟目录干扰项，不应被 D:\\work\\proj 前缀命中",
            ),
        ];

        for (path, name, ext, kind, mtime, size, content) in records {
            writer.add_document(doc!(
                fields.path => path,
                fields.name => name,
                fields.ext => ext,
                fields.content => content,
                fields.mtime => mtime,
                fields.size => size,
                fields.kind => kind,
                fields.path_text => path,
                fields.name_chars => name,
                fields.content_chars => content,
                fields.name_prefixes => name,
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

        // 1) 目录前缀隔离 + 最新截图 OCR 查询（kind="image"）
        let shots = searcher.recent_files(&RecentFilesOptions {
            since_unix_ms: Some(1_700_000_000_000),
            until_unix_ms: None,
            ext_group: None,
            kind: Some("image"),
            path_prefix: Some(r"D:\work\proj"),
            limit: 10,
            offset: 0,
            excerpt_chars: 120,
        })?;
        assert_eq!(shots.total, 2);
        assert_eq!(shots.hits[0].path, r"D:\work\proj\shots\err_latest.png");
        assert_eq!(
            shots.hits[0].excerpt.as_deref(),
            Some("Error E0599: no method named `foo` found for struct `Bar`")
        );
        // 空白/尚未完成 OCR 的图片 excerpt 应为 None
        assert_eq!(shots.hits[1].path, r"D:\work\proj\shots\pending_ocr.png");
        assert_eq!(shots.hits[1].excerpt, None);

        // 2) 时间区间 [100s, 350s] + kind="text" + PDF \x0C 换行清洗 + 分页
        let docs_p1 = searcher.recent_files(&RecentFilesOptions {
            since_unix_ms: Some(1_700_000_100_000),
            until_unix_ms: Some(1_700_000_350_000),
            ext_group: Some(&["md", "pdf"]),
            kind: Some("text"),
            path_prefix: Some("D:/work/proj"),
            limit: 1,
            offset: 0,
            excerpt_chars: 20,
        })?;
        assert_eq!(docs_p1.total, 2);
        assert_eq!(docs_p1.hits.len(), 1);
        assert_eq!(docs_p1.hits[0].path, r"D:\work\proj\notes.md");

        let docs_p2 = searcher.recent_files(&RecentFilesOptions {
            since_unix_ms: Some(1_700_000_100_000),
            until_unix_ms: Some(1_700_000_350_000),
            ext_group: Some(&["md", "pdf"]),
            kind: Some("text"),
            path_prefix: Some("D:/work/proj"),
            limit: 1,
            offset: 1,
            excerpt_chars: 100,
        })?;
        assert_eq!(docs_p2.total, 2);
        assert_eq!(docs_p2.hits[0].path, r"D:\work\proj\report.pdf");
        assert_eq!(
            docs_p2.hits[0].excerpt.as_deref(),
            Some("第一页季度营收综述\n第二页成本拆解")
        );

        // 3) excerpt_chars = 0 时不返回摘录
        let no_excerpt = searcher.recent_files(&RecentFilesOptions {
            excerpt_chars: 0,
            limit: 2,
            ..Default::default()
        })?;
        assert_eq!(no_excerpt.total, 5);
        assert!(no_excerpt.hits.iter().all(|h| h.excerpt.is_none()));

        // 4) 非法 kind 或颠倒时间窗口应报错
        assert!(
            searcher
                .recent_files(&RecentFilesOptions {
                    kind: Some("bogus"),
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            searcher
                .recent_files(&RecentFilesOptions {
                    since_unix_ms: Some(200),
                    until_unix_ms: Some(100),
                    ..Default::default()
                })
                .is_err()
        );

        Ok(())
    }
}
