//! 多路同义词并行检索与倒数排名融合（Reciprocal Rank Fusion, RRF）。
//!
//! 本地 BM25 词法索引不依赖 1 GB 级本地向量模型，而是让上层 AI Agent 在单次调用里并发扇出
//! `2..=10` 组中英双语、领域同义词、缩写或拼音首字母子查询（如
//! `["报销 差旅", "reimbursement", "住宿标准", "bxgf"]`），在毫秒级内用 RRF 公式
//! `score(d) = Σ 1 / (k + rank_i(d))` 融合多路候选集，既显著提升跨表述召回率，
//! 又把同时命中多路同义词的高置信文档自然推到榜首。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use anyhow::{Result, bail};

use crate::Searcher;
use crate::searcher::{SearchFilters, SortMode};

/// 标准倒数排名融合（Reciprocal Rank Fusion）平滑常数 `k = 60.0`（Cormack et al., SIGIR 2009）。
pub const RRF_K: f32 = 60.0;

/// 单次 RRF 融合允许的最大子查询路数。
pub const MAX_MULTI_SEARCH_QUERIES: usize = 10;

/// 单路子查询的精确命中统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryHitStat {
    /// 经首尾空白裁剪、去重后的子查询串。
    pub query: String,
    /// 该路子查询在索引中的精确匹配文档总数（不受候选池深度截断）。
    pub total_hits: usize,
    /// 若该路子查询解析或执行失败（被单路容错跳过），记录错误信息；成功时为 `None`。
    pub error: Option<String>,
}

/// 多路 RRF 融合后的单条命中文档。
#[derive(Debug, Clone)]
pub struct MultiSearchHit {
    /// 命中文件的完整路径。
    pub path: String,
    /// 文件扩展名（不含点，小写），无扩展名时为空串。
    pub ext: String,
    /// 多路倒数排名累加得分 `Σ 1.0 / (RRF_K + rank)`（`rank` 从 1 起计）。
    pub rrf_score: f32,
    /// 该文档在所有命中的子查询中取得的最高单路 BM25 分数。
    pub best_bm25_score: f32,
    /// 命中该文档的子查询列表（保持输入顺序，去重无重复）。
    pub matched_queries: Vec<String>,
    /// 来自该文档单路排名最靠前（名次相同时取 BM25 分数更高者）那一路的命中上下文摘要。
    pub snippet: String,
    /// `snippet` 内命中词的 UTF-8 字节高亮区间（有序且互不重叠）。
    pub highlighted: Vec<Range<usize>>,
    /// 来自代表那一路命中文档的 1-based 首处命中行号（文本/代码文件）。
    pub first_line: Option<usize>,
    /// 来自代表那一路命中文档的 1-based 首处命中页码（分页 PDF）。
    pub first_page: Option<usize>,
}

/// 多路同义词 RRF 融合检索结果。
#[derive(Debug, Clone)]
pub struct MultiSearchResult {
    /// 按 `rrf_score` 降序排列并按 `limit` 截断后的融合命中列表。
    pub hits: Vec<MultiSearchHit>,
    /// 各有效子查询各自的全库精确命中总数（按输入去重顺序排列）。
    pub per_query_totals: Vec<QueryHitStat>,
    /// 所有子查询候选池去重合并后的唯一候选文档总数（按 `limit` 截断前）。
    pub unique_candidates: usize,
}

struct CandidateAcc {
    path: String,
    ext: String,
    rrf_score: f32,
    best_bm25_score: f32,
    rep_has_body_anchor: bool,
    rep_rank: usize,
    rep_score: f32,
    matched_queries: Vec<String>,
    snippet: String,
    highlighted: Vec<Range<usize>>,
    first_line: Option<usize>,
    first_page: Option<usize>,
}

impl Searcher {
    /// 对 `1..=10` 路同义词/多表述子查询执行检索并用倒数排名融合（RRF）合并排序。
    ///
    /// - 先对输入子查询裁剪首尾空白、剔除空串并在保持原顺序的前提下精确去重；
    ///   若输入超过 [`MAX_MULTI_SEARCH_QUERIES`]（10 路）或清洗后无有效查询词则返回错误。
    /// - 每路子查询取 `limit.saturating_mul(3).clamp(30, 120)` 条相关性候选参与融合，
    ///   第 `idx` 条（0-based，`rank = idx + 1`）累加 `1.0 / (RRF_K + rank as f32)`。
    /// - 代表摘要（`snippet` / `highlighted`）取自将该文档排在最靠前名次的那路子查询
    ///   （名次相同时取单路 BM25 分数更高者）。
    /// - 融合结果按 `rrf_score` 降序排列；若分数相同，依次按 `matched_queries.len()` 降序、
    ///   `best_bm25_score` 降序、`path` 字典序升序稳定决胜，最后截断至 `limit` 条。
    pub fn multi_search_rrf(
        &self,
        queries: &[String],
        limit: usize,
        ext_group: Option<&[&str]>,
        path_prefix: Option<&str>,
    ) -> Result<MultiSearchResult> {
        self.multi_search_rrf_with_filters(
            queries,
            limit,
            SearchFilters {
                ext_group,
                path_prefix,
                ..SearchFilters::default()
            },
        )
    }

    /// 带完整正/反过滤条件（`ext_group` / `exclude_exts` / `path_prefix` / `exclude_paths`）
    /// 的多路同义词 RRF 融合检索入口。
    pub fn multi_search_rrf_with_filters(
        &self,
        queries: &[String],
        limit: usize,
        filters: SearchFilters<'_>,
    ) -> Result<MultiSearchResult> {
        if limit == 0 {
            bail!(crate::i18n::tr_str("limit 必须大于 0"));
        }
        if queries.len() > MAX_MULTI_SEARCH_QUERIES {
            bail!(tr!(
                "multi_search 最多支持 {} 路子查询，当前传入 {} 路",
                MAX_MULTI_SEARCH_QUERIES,
                queries.len()
            ));
        }

        let mut seen = HashSet::with_capacity(queries.len());
        let mut deduped: Vec<String> = Vec::with_capacity(queries.len());
        for raw in queries {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let dedup_key: String = trimmed.chars().flat_map(char::to_lowercase).collect();
            if seen.insert(dedup_key) {
                deduped.push(trimmed.to_owned());
            }
        }

        if deduped.is_empty() {
            bail!(crate::i18n::tr_str("multi_search 至少需要 1 个非空查询词"));
        }

        let per_query_depth = limit.saturating_mul(3).clamp(30, 300);
        let mut per_query_totals = Vec::with_capacity(deduped.len());
        let mut fused: HashMap<String, CandidateAcc> = HashMap::new();
        let mut succeeded_count = 0usize;
        let mut first_err: Option<anyhow::Error> = None;

        for q in &deduped {
            let page = match self.search_paged_with_filters(
                q,
                per_query_depth,
                0,
                SortMode::Relevance,
                filters,
            ) {
                Ok(page) => {
                    succeeded_count += 1;
                    page
                }
                Err(err) => {
                    let err_msg = err.to_string();
                    first_err.get_or_insert(err);
                    per_query_totals.push(QueryHitStat {
                        query: q.clone(),
                        total_hits: 0,
                        error: Some(err_msg),
                    });
                    continue;
                }
            };
            per_query_totals.push(QueryHitStat {
                query: q.clone(),
                total_hits: page.total,
                error: None,
            });

            for (idx, hit) in page.hits.into_iter().enumerate() {
                let rank = idx + 1;
                let contrib = 1.0 / (RRF_K + rank as f32);
                let doc_key = crate::meta::normalize_path_key(Path::new(&hit.path));
                let hit_has_body_anchor = !hit.highlighted.is_empty()
                    || hit.first_line.is_some()
                    || hit.first_page.is_some();

                match fused.get_mut(&doc_key) {
                    Some(acc) => {
                        acc.rrf_score += contrib;
                        if hit.score > acc.best_bm25_score {
                            acc.best_bm25_score = hit.score;
                        }
                        if !acc.matched_queries.iter().any(|existing| existing == q) {
                            acc.matched_queries.push(q.clone());
                        }
                        // 代表摘要（snippet + highlighted）与定位锚点（first_line + first_page）
                        // 必须成套原子更新，且带正文高亮/定位锚点的命中始终优先于纯文件名无高亮兜底，
                        // 彻底杜绝“摘要是第 1 行无高亮、行号却指向第 320 行”的跨子查询撕裂。
                        let should_replace_rep = (hit_has_body_anchor && !acc.rep_has_body_anchor)
                            || (hit_has_body_anchor == acc.rep_has_body_anchor
                                && (rank < acc.rep_rank
                                    || (rank == acc.rep_rank && hit.score > acc.rep_score)));
                        if should_replace_rep {
                            acc.rep_has_body_anchor = hit_has_body_anchor;
                            acc.rep_rank = rank;
                            acc.rep_score = hit.score;
                            acc.ext = hit.ext;
                            acc.snippet = hit.snippet;
                            acc.highlighted = hit.highlighted;
                            acc.first_line = hit.first_line;
                            acc.first_page = hit.first_page;
                        }
                    }
                    None => {
                        fused.insert(
                            doc_key,
                            CandidateAcc {
                                path: hit.path,
                                ext: hit.ext,
                                rrf_score: contrib,
                                best_bm25_score: hit.score,
                                rep_has_body_anchor: hit_has_body_anchor,
                                rep_rank: rank,
                                rep_score: hit.score,
                                matched_queries: vec![q.clone()],
                                snippet: hit.snippet,
                                highlighted: hit.highlighted,
                                first_line: hit.first_line,
                                first_page: hit.first_page,
                            },
                        );
                    }
                }
            }
        }

        if succeeded_count == 0 {
            return Err(first_err.expect("at least one deduped query failed"));
        }

        let unique_candidates = fused.len();
        let mut hits: Vec<MultiSearchHit> = fused
            .into_values()
            .map(|acc| MultiSearchHit {
                path: acc.path,
                ext: acc.ext,
                rrf_score: acc.rrf_score,
                best_bm25_score: acc.best_bm25_score,
                matched_queries: acc.matched_queries,
                snippet: acc.snippet,
                highlighted: acc.highlighted,
                first_line: acc.first_line,
                first_page: acc.first_page,
            })
            .collect();

        hits.sort_by(|a, b| {
            b.rrf_score
                .total_cmp(&a.rrf_score)
                .then_with(|| b.matched_queries.len().cmp(&a.matched_queries.len()))
                .then_with(|| b.best_bm25_score.total_cmp(&a.best_bm25_score))
                .then_with(|| a.path.cmp(&b.path))
        });
        hits.truncate(limit);

        Ok(MultiSearchResult {
            hits,
            per_query_totals,
            unique_candidates,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_search_rrf_boosts_consensus_doc_above_single_query_winner() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-rrf-").tempdir()?;

        // single_cn.md 高频重复中文词，在单路 "报销" 查询中 BM25 排第 1，但不含英文或住宿标准。
        std::fs::write(
            target_dir.path().join("single_cn.md"),
            "报销 报销 报销 报销 流程草稿备忘。",
        )?;
        // single_en.md 高频重复英文词，在单路 "reimbursement" 查询中 BM25 排第 1，但不含中文。
        std::fs::write(
            target_dir.path().join("single_en.md"),
            "reimbursement reimbursement reimbursement memo draft.",
        )?;
        // consensus_policy.md 同时覆盖中英双语同义词与具体条款，单路各排第 2，但两路同时命中，
        // RRF 分数 2 * 1/(60+2) = 0.03226 > 单路第 1 的 1/(60+1) = 0.01639！
        std::fs::write(
            target_dir.path().join("consensus_policy.md"),
            "2026 差旅报销与住宿标准总则（Travel Reimbursement Policy）：一线城市上限 650 元/晚。",
        )?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        let res = searcher.multi_search_rrf(
            &[
                "  报销 ".to_string(),
                "reimbursement".to_string(),
                "报销".to_string(), // 重复项应被自动去重，不重复计分
                "   ".to_string(),  // 纯空白应被忽略
            ],
            10,
            None,
            None,
        )?;

        assert_eq!(
            res.per_query_totals,
            vec![
                QueryHitStat {
                    query: "报销".to_string(),
                    total_hits: 2,
                    error: None,
                },
                QueryHitStat {
                    query: "reimbursement".to_string(),
                    total_hits: 2,
                    error: None,
                },
            ]
        );
        assert_eq!(res.unique_candidates, 3);
        assert_eq!(res.hits.len(), 3);

        let top = &res.hits[0];
        assert!(
            top.path.ends_with("consensus_policy.md"),
            "同时命中双语子查询的文档应当通过 RRF 跃居第 1，实际榜首: {}",
            top.path
        );
        assert_eq!(
            top.matched_queries,
            vec!["报销".to_string(), "reimbursement".to_string()]
        );
        assert!(
            top.rrf_score > res.hits[1].rrf_score,
            "2 路第 2 名的 RRF 分数 ({}) 应高于单路第 1 名 ({})",
            top.rrf_score,
            res.hits[1].rrf_score
        );
        assert!(!top.highlighted.is_empty());
        Ok(())
    }

    #[test]
    fn multi_search_rrf_respects_ext_path_prefix_and_validates_query_bounds() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-rrf-scope-")
            .tempdir()?;
        let finance = root.path().join("finance");
        let finance_old = root.path().join("finance_archive");
        std::fs::create_dir_all(&finance)?;
        std::fs::create_dir_all(&finance_old)?;

        std::fs::write(finance.join("guide.md"), "差旅报销 reimbursement 标准")?;
        std::fs::write(finance.join("notes.txt"), "差旅报销 txt 备忘")?;
        std::fs::write(
            finance_old.join("legacy.md"),
            "差旅报销 reimbursement 旧版归档",
        )?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 空列表或全空白应报错
        assert!(searcher.multi_search_rrf(&[], 10, None, None).is_err());
        assert!(
            searcher
                .multi_search_rrf(&["  ".to_string(), "".to_string()], 10, None, None)
                .is_err()
        );

        // 超过 10 路查询应报错
        let too_many: Vec<String> = (0..11).map(|i| format!("term_{i}")).collect();
        assert!(
            searcher
                .multi_search_rrf(&too_many, 10, None, None)
                .is_err()
        );

        // ext_group + path_prefix（同时验证不泄漏 finance_archive 兄弟目录）
        let prefix = finance.to_string_lossy();
        let scoped = searcher.multi_search_rrf(
            &["报销".to_string(), "reimbursement".to_string()],
            5,
            Some(&["md"]),
            Some(&prefix),
        )?;
        assert_eq!(scoped.unique_candidates, 1);
        assert_eq!(scoped.hits.len(), 1);
        assert!(scoped.hits[0].path.ends_with("guide.md"));
        assert_eq!(scoped.hits[0].ext, "md");

        // exclude_exts + exclude_paths + first_line 验证
        std::fs::write(finance.join("noisy.csv"), "col\n报销 reimbursement\n")?;
        std::fs::write(
            finance.join("policy_lines.md"),
            "第一行标题\n第二行概述\n第三行 差旅报销 reimbursement 条款",
        )?;
        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;
        let fin_archive_str = finance_old.to_string_lossy();
        let filtered = searcher.multi_search_rrf_with_filters(
            &["报销".to_string(), "reimbursement".to_string()],
            10,
            SearchFilters {
                exclude_exts: Some(&["csv", "txt"]),
                exclude_paths: Some(&[fin_archive_str.as_ref()]),
                ..SearchFilters::default()
            },
        )?;
        assert_eq!(filtered.hits.len(), 2);
        assert!(filtered.hits.iter().all(|h| h.ext == "md"));
        let line_hit = filtered
            .hits
            .iter()
            .find(|h| h.path.ends_with("policy_lines.md"))
            .expect("应命中 policy_lines.md");
        assert_eq!(line_hit.first_line, Some(3));
        Ok(())
    }

    #[test]
    fn multi_search_isolates_single_bad_subquery_and_fails_only_when_all_fail() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-rrf-isolate-")
            .tempdir()?;
        std::fs::write(root.path().join("guide.md"), "差旅报销 reimbursement 规范")?;
        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 一路非法 mtime: 过滤器不应连坐正常子查询
        let partial = searcher.multi_search_rrf(
            &["mtime:>abc".to_string(), "reimbursement".to_string()],
            10,
            None,
            None,
        )?;
        assert_eq!(partial.per_query_totals.len(), 2);
        assert_eq!(partial.per_query_totals[0].total_hits, 0);
        assert!(
            partial.per_query_totals[0].error.is_some(),
            "报错的子查询应透出 error 字段"
        );
        assert_eq!(partial.per_query_totals[1].total_hits, 1);
        assert_eq!(partial.per_query_totals[1].error, None);
        assert_eq!(partial.hits.len(), 1);
        assert!(partial.hits[0].path.ends_with("guide.md"));

        // 全部子查询都非法时才报错
        assert!(
            searcher
                .multi_search_rrf(&["mtime:>abc".to_string()], 10, None, None)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn multi_search_prevents_snippet_line_tearing_and_case_duplicate_score_inflation() -> Result<()>
    {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-rrf-tear-")
            .tempdir()?;

        // target_name_hit.md：文件名命中第 1 路 "target_name_hit"（排第 1，无正文高亮），
        // 正文第 12 行命中第 2 路 "deep_body_clause"（带高亮与 first_line=12）。
        let mut lines = vec!["第一行：文档封面标题无关键词".to_string()];
        for i in 2..12 {
            lines.push(format!("第 {i} 行：常规前言填充文本"));
        }
        lines.push("第 12 行：核心条款 deep_body_clause 详细约定".to_string());
        std::fs::write(root.path().join("target_name_hit.md"), lines.join("\n"))?;

        // 另一篇文档只在正文含 "API"，测试 ["API", "api"] 大小写重复子查询不会双倍刷分超过单路正常文档
        std::fs::write(root.path().join("api_doc.md"), "API gateway spec")?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let searcher = Searcher::open(index_dir.path())?;

        // 无论纯文件名命中排在前还是后，代表 snippet/highlighted 与 first_line 都必须成套指向第 12 行正文命中
        for queries in [
            vec![
                "target_name_hit".to_string(),
                "deep_body_clause".to_string(),
            ],
            vec![
                "deep_body_clause".to_string(),
                "target_name_hit".to_string(),
            ],
        ] {
            let res = searcher.multi_search_rrf(&queries, 10, None, None)?;
            let hit = res
                .hits
                .iter()
                .find(|h| h.path.ends_with("target_name_hit.md"))
                .unwrap();
            assert_eq!(hit.first_line, Some(12));
            assert!(
                !hit.highlighted.is_empty() && hit.snippet.contains("deep_body_clause"),
                "代表摘要必须与 first_line=12 成套对齐，不能出现第 1 行无高亮撕裂: snippet={:?}",
                hit.snippet
            );
        }

        // 大小写仅异的重复子查询应被归一去重为 1 路
        let dedup_res = searcher.multi_search_rrf(
            &["API".to_string(), "api".to_string(), " Api ".to_string()],
            10,
            None,
            None,
        )?;
        assert_eq!(dedup_res.per_query_totals.len(), 1);
        assert_eq!(dedup_res.per_query_totals[0].query, "API");
        let expected_single_rrf = 1.0 / (RRF_K + 1.0);
        assert!((dedup_res.hits[0].rrf_score - expected_single_rrf).abs() < 1e-6);

        // limit == 0 必须显式报错，不能触发底层 TopDocs panic
        assert!(
            searcher
                .multi_search_rrf(&["api".to_string()], 0, None, None)
                .is_err()
        );

        Ok(())
    }

    #[test]
    fn multi_search_merges_path_case_verbatim_variants_and_scales_depth_to_300() -> Result<()> {
        use tantivy::doc;
        use tantivy::query::QueryParser;

        let (schema, fields) = crate::build_schema();
        let index = tantivy::Index::create_in_ram(schema);
        crate::register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 30_000_000)?;

        // 模拟跨代/跨写路径遗留的同一物理路径大小写与 `\\?\` 变体，融合时应合并为 1 条候选
        writer.add_document(doc!(
            fields.path => r"D:\Docs\Policy.md",
            fields.name => "Policy.md",
            fields.ext => "md",
            fields.content => "alpha_synonym_only",
            fields.mtime => 1i64,
            fields.size => 32u64,
            fields.kind => "text",
            fields.path_text => r"D:\Docs\Policy.md",
            fields.name_chars => "Policy.md",
            fields.content_chars => "alpha_synonym_only",
            fields.name_prefixes => "Policy.md",
            fields.content_prefixes => "alpha_synonym_only",
        ))?;
        writer.add_document(doc!(
            fields.path => r"\\?\d:\docs\policy.md",
            fields.name => "policy.md",
            fields.ext => "md",
            fields.content => "line1\nbeta_synonym_only_on_line2",
            fields.mtime => 1i64,
            fields.size => 32u64,
            fields.kind => "text",
            fields.path_text => r"\\?\d:\docs\policy.md",
            fields.name_chars => "policy.md",
            fields.content_chars => "line1\nbeta_synonym_only_on_line2",
            fields.name_prefixes => "policy.md",
            fields.content_prefixes => "line1\nbeta_synonym_only_on_line2",
        ))?;

        // 额外写入 180 篇仅单路命中的普通文档，验证 limit=80 时 per_query_depth(240 > 旧 120) 不发生截断饥饿
        for id in 0..180 {
            let p = format!(r"D:\Docs\bulk_{id:03}.md");
            let body = format!("bulk_common_term item_{id:03}");
            writer.add_document(doc!(
                fields.path => p.as_str(),
                fields.name => "bulk.md",
                fields.ext => "md",
                fields.content => body.as_str(),
                fields.mtime => 1i64,
                fields.size => 16u64,
                fields.kind => "text",
                fields.path_text => p.as_str(),
                fields.name_chars => "",
                fields.content_chars => body.as_str(),
                fields.name_prefixes => "bulk md",
                fields.content_prefixes => body.as_str(),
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

        if cfg!(windows) {
            let merged = searcher.multi_search_rrf(
                &[
                    "alpha_synonym_only".to_string(),
                    "beta_synonym_only_on_line2".to_string(),
                ],
                10,
                None,
                None,
            )?;
            assert_eq!(
                merged.unique_candidates, 1,
                "Windows 下大小写与 \\\\?\\ 变体路径应按 normalize_path_key 聚合为单篇候选"
            );
            assert_eq!(merged.hits[0].matched_queries.len(), 2);
        }

        let wide = searcher.multi_search_rrf(&["bulk_common_term".to_string()], 80, None, None)?;
        assert_eq!(
            wide.unique_candidates, 180,
            "limit=80 时 per_query_depth 应扩展至 240（上限 300），覆盖全部 180 篇候选而不卡在旧 120 上限"
        );
        assert_eq!(wide.hits.len(), 80);

        Ok(())
    }
}
