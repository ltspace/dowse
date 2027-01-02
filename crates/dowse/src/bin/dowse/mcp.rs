//! `dowse mcp`：stdio 传输的只读 MCP server，把本地索引暴露给 AI agent。
//!
//! 安全边界（见 docs/DESIGN-M5-MCP.md 第二、三节）：
//! - 这个进程绝不碰 IndexWriter，没有任何会修改索引的工具；
//! - 每次工具调用前都对 reader 做一次 reload，读到浮窗侧最新提交的段；
//! - 索引不存在/损坏时返回结构化的工具级错误（`isError: true` + 建库指引），不 panic。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dowse::{
    IndexStatus, MAX_MULTI_SEARCH_QUERIES, MultiSearchHit, PreviewDetail, QueryHitStat,
    RecentFileHit, RecentFilesOptions, SearchFilters, SearchHit, Searcher, SortMode,
};
use rmcp::handler::server::router::prompt::PromptRouter;
use rmcp::handler::server::tool::{IntoCallToolResult, schema_for_output};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{
    CallToolResponse, CallToolResult, GetPromptResult, Implementation, InitializeResult,
    PromptMessage, Role, ServerCapabilities,
};
use rmcp::{
    ErrorData as McpError, ServerHandler, prompt, prompt_handler, prompt_router, tool,
    tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// 命中片段里高亮命中词的前后缀标记（不透出字节区间，agent 直接可读）。
const HL_OPEN: &str = "«";
const HL_CLOSE: &str = "»";

/// search 工具的默认返回条数。
const DEFAULT_SEARCH_LIMIT: usize = 10;
/// multi_search 与 recent_files 工具的默认返回条数。
const DEFAULT_MULTI_SEARCH_LIMIT: usize = 15;
const DEFAULT_RECENT_LIMIT: usize = 15;

/// 避免失控的 agent 一次把整个索引搬进上下文。
const MAX_SEARCH_LIMIT: usize = 100;
const MAX_SEARCH_OFFSET: usize = 10_000;

/// 多窗口 preview 默认与上限窗口数。
const DEFAULT_PREVIEW_WINDOWS: usize = 8;
const MAX_PREVIEW_WINDOWS: usize = 24;

/// recent_files 默认附带的开头摘录字符数。
const DEFAULT_RECENT_EXCERPT_CHARS: usize = 360;

const DEFAULT_READ_CHARS: usize = 4_000;
const MAX_READ_CHARS: usize = 8_000;

/// 单条查询串最大字节长度上限，防止超长布尔查询阻塞解析或撑爆内存。
const MAX_QUERY_BYTES: usize = 4_096;
/// `preview` 多窗口累计正文片段的 Unicode 字符数预算上限。
const MAX_PREVIEW_TOTAL_CHARS: usize = 32_000;
/// `search` / `multi_search` / `recent_files` 单次响应总文本（路径 + 摘要/摘录）字符预算上限。
const MAX_TOOL_TEXT_BUDGET_CHARS: usize = 32_000;

/// `DowseMcpServer` 空闲超过 45s 自动卸载缓存的 `Searcher`，释放 Windows `MmapDirectory` 文件映射句柄。
const SEARCHER_IDLE_TTL: Duration = Duration::from_secs(45);
const SEARCHER_REAP_INTERVAL: Duration = Duration::from_secs(15);

const MS_PER_SEC: i64 = 1_000;
const MS_PER_MIN: i64 = 60 * MS_PER_SEC;
const MS_PER_HOUR: i64 = 60 * MS_PER_MIN;
const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;
const MS_PER_WEEK: i64 = 7 * MS_PER_DAY;

// ---------- 工具参数 ----------

/// 兼容 LLM 传入逗号分隔字符串（`"md,pdf"`）或字符串数组（`["md", "pdf"]`）的扩展名反序列化器。
/// 字段 Rust 类型仍保持 `Option<String>`，不改变生成的 MCP JSON Schema。
fn deserialize_opt_csv_or_seq<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct CsvOrSeqVisitor;

    impl<'de> serde::de::Visitor<'de> for CsvOrSeqVisitor {
        type Value = Option<String>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a comma-separated string, an array of strings, or null")
        }

        fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D2>(self, d: D2) -> std::result::Result<Self::Value, D2::Error>
        where
            D2: serde::Deserializer<'de>,
        {
            d.deserialize_any(self)
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
            Ok(Some(v.to_owned()))
        }

        fn visit_string<E: serde::de::Error>(
            self,
            v: String,
        ) -> std::result::Result<Self::Value, E> {
            Ok(Some(v))
        }

        fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            let mut items = Vec::new();
            while let Some(elem) = seq.next_element::<String>()? {
                items.push(elem);
            }
            Ok(Some(items.join(",")))
        }
    }

    deserializer.deserialize_any(CsvOrSeqVisitor)
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SearchParams {
    /// 查询词，支持空格/逗号分隔多标签（AND 语义，如 `"dog", "cat"`）和 "短语查询"。
    /// 也支持内联操作符：`text:关键词` / `content:关键词`（仅匹配正文或图片 OCR 文字，不匹配文件名）、
    /// `path:关键词`（按路径匹配）、`mtime:>2026-01-01`/`mtime:<=2026-07`（按修改
    /// 日期，支持 > >= < <=，日期写 YYYY-MM-DD 或 YYYY-MM）、`size:>10mb`/`size:<500kb`
    /// （按体积，单位 kb/mb/gb）、`A OR B`（大写 OR 分组，组内是 AND）、
    /// `-词` 或 `NOT 词`（排除）。带空格的操作数加引号，如 `text:"dark mode"`、`path:"我的 文档"`
    pub query: String,
    /// 最多返回几条，默认 10；和 offset 搭配翻页
    #[schemars(range(min = 1, max = MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// 跳过前多少条命中再取，默认 0；和 limit 搭配翻页（取第 2 页就传 offset=limit）。
    /// 返回里的 total_hits 是匹配总数，offset + 本页条数 < total_hits 就说明后面还有
    #[schemars(range(max = MAX_SEARCH_OFFSET))]
    pub offset: Option<usize>,
    /// 只保留这些扩展名的结果（不含点）。逗号分隔可给多个，如 "md" 或 "md,pdf,txt"；
    /// 不需要按扩展名过滤就整个字段别传（传空串或纯逗号会报参数错误）
    #[serde(default, deserialize_with = "deserialize_opt_csv_or_seq")]
    pub ext: Option<String>,
    /// 排除这些扩展名的结果（不含点，逗号分隔，如 `"csv,log,json"`）；不需要排除请省略
    #[serde(default, deserialize_with = "deserialize_opt_csv_or_seq")]
    pub exclude_ext: Option<String>,
    /// 将搜索结果严格限定在该目录路径（含子目录）内部的文件，如 `"D:\\projects\\api"` 或 `"D:/projects/api"`。
    /// 自动兼容正反斜杠、大小写与 Windows `\\?\` 前缀，并强制要求精确目录分隔符边界（例如 `"D:\\docs"`
    /// 不会误命中兄弟目录 `"D:\\docs2"` 或 `"D:\\docs中文"`），免去在 `query` 中手写 `path:` 与转义反斜杠。
    /// 不需要限定目录时请省略该字段（传空串会报参数错误）
    pub path_prefix: Option<String>,
    /// 排除位于这些目录路径（含子目录）内部的文件（精确目录分隔符边界），如 `["D:/projects/api/tests"]`；不需要排除请省略
    pub exclude_path: Option<Vec<String>>,
    /// 排序方式：relevance（默认，按相关度）/ mtime（按修改时间，新的在前）/
    /// size（按体积，大的在前）。非 relevance 排序下 BM25 分数没有意义，结果里
    /// 不返回 score 字段。传其它值会报参数错误
    pub sort: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct MultiSearchParams {
    /// 1..=10 组并行的同义词、中英双语等价词、领域术语或拼音首字母子查询，例如
    /// `["报销 差旅", "reimbursement", "住宿标准", "bxgf"]`。每路独立检索后按倒数排名融合（RRF）
    /// 汇总排序，同时命中多路表述的高置信文档会自动排到最前。
    #[schemars(length(min = 1, max = MAX_MULTI_SEARCH_QUERIES))]
    pub queries: Vec<String>,
    /// 融合后最多返回几条结果，默认 15，范围 1..=100
    #[schemars(range(min = 1, max = MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// 只保留这些扩展名的结果（不含点，逗号分隔，如 `"md,pdf,docx"`）；不需要过滤请省略
    #[serde(default, deserialize_with = "deserialize_opt_csv_or_seq")]
    pub ext: Option<String>,
    /// 排除这些扩展名的结果（不含点，逗号分隔，如 `"csv,log,json"`）；不需要排除请省略
    #[serde(default, deserialize_with = "deserialize_opt_csv_or_seq")]
    pub exclude_ext: Option<String>,
    /// 将所有子查询严格限定在该目录（含子目录）内部，如 `"D:/projects/api"`；不需要限定请省略
    pub path_prefix: Option<String>,
    /// 排除位于这些目录（含子目录）内部的文件（精确目录分隔符边界）；不需要排除请省略
    pub exclude_path: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RecentFilesParams {
    /// 修改时间起点（含边界）：支持相对当前时间的时长（如 `"15m"`、`"30m"`、`"2h"`、`"24h"`、
    /// `"7d"`、`"30d"`、`"2w"`，大小写不敏感，单位 `s/m/h/d/w`）、日历日期（`"YYYY-MM-DD"` 或
    /// `"YYYY-MM"`，按 UTC 当天/当月 00:00 起）、RFC3339 时间戳（如 `"2026-03-15T10:00:00Z"` 或
    /// `"+08:00"`）或 Unix 毫秒整数字符串。省略表示不限下界。
    pub since: Option<String>,
    /// 修改时间终点（含边界）：格式同 `since`；若传 `"YYYY-MM-DD"` 或 `"YYYY-MM"` 则包含该日/该月完整结束时刻。
    pub until: Option<String>,
    /// 只保留这些扩展名（不含点，逗号分隔，如 `"png,jpg,webp"` 或 `"md,pdf,docx,xlsx"`）；不需要过滤请省略
    #[serde(default, deserialize_with = "deserialize_opt_csv_or_seq")]
    pub ext: Option<String>,
    /// 按索引记录种类过滤：`"image"` 仅看截图与图片（含离线 OCR 文字摘录），`"text"` 仅看文档/代码/PDF/Office，
    /// `"video"` / `"audio"` 仅看视频 / 音频（索引了文件名、所在目录名，以及开启后的视频字幕和 MP3 标签），
    /// 省略或传 `"all"` 表示全部
    pub kind: Option<String>,
    /// 将结果严格限定在该目录（含子目录）内部，如 `"C:/Users/me/Pictures/Screenshots"`；不需要限定请省略
    pub path_prefix: Option<String>,
    /// 单页最多返回几条，默认 15，范围 1..=100
    #[schemars(range(min = 1, max = MAX_SEARCH_LIMIT))]
    pub limit: Option<usize>,
    /// 跳过前多少条记录再取（配合 `total_hits` 翻页），默认 0，上限 10000
    #[schemars(range(max = MAX_SEARCH_OFFSET))]
    pub offset: Option<usize>,
    /// 是否附带已索引正文或截图离线 OCR 文字的开头摘录（360 字），默认 `true`
    pub include_excerpt: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreviewParams {
    /// 目标文件的完整路径，取自 search / multi_search / recent_files 结果里的 path 字段
    pub path: String,
    /// 定位高亮用的查询词，通常和 search 时用的一致
    pub query: String,
    /// 最多返回几个不重叠的命中上下文窗口（同文件多处命中自动按约 1200 字聚类），默认 8，范围 1..=24
    #[schemars(range(min = 1, max = MAX_PREVIEW_WINDOWS))]
    pub max_windows: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFileChunkParams {
    /// 目标文件的完整路径，必须来自 search / multi_search / recent_files 结果
    pub path: String,
    /// 从第几个 Unicode 字符开始，默认 0；可直接传入 `preview` 命中窗口里的 `char_offset` 直达目标段落/页码
    pub offset_chars: Option<usize>,
    /// 本次最多返回多少个 Unicode 字符，默认 4000，上限 8000
    #[schemars(range(min = 1, max = MAX_READ_CHARS))]
    pub max_chars: Option<usize>,
}

// ---------- 内置 Prompt 参数 ----------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InspectLatestScreenshotArgs {
    /// 回溯多长时间内的最新截图，默认 `"1h"`（支持 `"15m"`、`"2h"`、`"24h"`、`"7d"` 等）
    pub since: Option<String>,
    /// 可选：仅在指定截图/项目目录下查找
    pub path_prefix: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WeeklyWorkDigestArgs {
    /// 回溯时间窗口，默认 `"7d"`（支持 `"24h"`、`"7d"`、`"2w"`、`"30d"` 或 `"YYYY-MM-DD"`）
    pub since: Option<String>,
    /// 可选：仅汇总指定工作区或文档目录下的文件变更
    pub path_prefix: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeepDocResearchArgs {
    /// 需要深入检索与交叉核实的主题、问题或技术方案名称
    pub topic: String,
    /// 可选：将检索限定在指定目录（含子目录）内
    pub path_prefix: Option<String>,
}

// ---------- 工具返回 ----------

// Deserialize 只给测试用（CallToolResult::into_typed 反序列化 structured_content
// 回一个具体类型来断言），运行时只往外序列化，不会反过来解。
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SearchHitOut {
    /// 命中文件的完整路径，可直接喂给 preview / read_file_chunk 工具
    pub path: String,
    /// BM25 相关度分数：只有 sort=relevance（默认）时才有意义并返回；按 mtime/size
    /// 排序时分数固定为 0、没有意义，这个字段整个省略（不是返回 0）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    /// 命中上下文片段，命中词用 «» 包起来
    pub snippet: String,
    /// 文件扩展名（不含点，小写），无扩展名是空串
    pub kind: String,
    /// 文本/代码文件的 1-based 首处正文命中行号（仅文件名命中或分页文档时省略）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_line: Option<usize>,
    /// 分页文档（如带分页符的 PDF）的 1-based 首处正文命中页码
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_page: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SearchOutput {
    pub hits: Vec<SearchHitOut>,
    /// 满足本次查询的命中总数（不受 limit/offset 截断）。配合 offset 判断要不要翻
    /// 下一页：offset + hits.len() < total_hits 就说明后面还有
    pub total_hits: usize,
    /// 索引里的文档总数（不是本次命中数），给 agent 判断索引规模用
    pub total_docs: u64,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct QueryHitStatOut {
    /// 去重清洗后的子查询串
    pub query: String,
    /// 该路子查询在索引里的精确命中文档总数
    pub total_hits: usize,
    /// 若该路子查询语法无效被单路容错隔离，透出具体错误描述；成功时省略
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct MultiSearchHitOut {
    /// 命中文件的完整路径，可直接传给 `preview` 或 `read_file_chunk`
    pub path: String,
    /// 多路倒数排名融合得分 `Σ 1 / (60 + rank)`；命中路数越多、各路名次越靠前则分数越高
    pub rrf_score: f32,
    /// 实际命中该文档的子查询列表（按输入顺序）
    pub matched_queries: Vec<String>,
    /// 来自该文档排名最靠前子查询的命中上下文片段，命中词用 «» 包起来
    pub snippet: String,
    /// 文件扩展名（不含点，小写），无扩展名是空串
    pub kind: String,
    /// 文本/代码文件的 1-based 首处正文命中行号（仅文件名命中或分页文档时省略）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_line: Option<usize>,
    /// 分页文档（如带分页符的 PDF）的 1-based 首处正文命中页码
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_page: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct MultiSearchOutput {
    /// 按 RRF 融合分数降序排列的命中文档列表
    pub hits: Vec<MultiSearchHitOut>,
    /// 各子查询的独立命中总数统计，便于判断哪些同义词真正召回了结果
    pub per_query_totals: Vec<QueryHitStatOut>,
    /// 多路候选池合并去重后的唯一候选文档数（截断前）
    pub unique_candidates: usize,
    /// 索引里的文档总数
    pub total_docs: u64,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RecentFileHitOut {
    /// 文件完整路径，可直接传给 `read_file_chunk` 或 `preview`
    pub path: String,
    /// 文件扩展名（不含点，小写），无扩展名是空串
    pub ext: String,
    /// 索引记录种类：`"image"`（截图/图片）、`"text"`（文档/代码/PDF/Office）、`"video"` 或 `"audio"`
    pub kind: String,
    /// 文件最后修改时间，Unix 毫秒时间戳
    pub mtime_unix_ms: i64,
    /// 文件体积（字节）
    pub size: u64,
    /// 已索引正文或图片离线 OCR 文本的开头摘录；未开启摘录或内容为空（如待 OCR 图片）时省略
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RecentFilesOutput {
    /// 按修改时间从新到旧排序的文件列表
    pub hits: Vec<RecentFileHitOut>,
    /// 满足筛选条件的文件总数（不受 `limit`/`offset` 截断）
    pub total_hits: usize,
    /// 索引里的文档总数
    pub total_docs: u64,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PreviewWindowOut {
    /// 当前命中窗口的上下文片段（约 1200 字），命中词用 «» 包起来
    pub snippet: String,
    /// 当前窗口起点在已索引全文中的 0-based Unicode 字符偏移，可直接传给 `read_file_chunk` 的 `offset_chars` 参数直达该段上下文
    pub char_offset: usize,
    /// 文本/代码文件的 1-based 命中起始行号
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// 分页文档（如带分页符的 PDF）的 1-based 命中页码
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PreviewOutput {
    /// 首个命中窗口的上下文片段（向后兼容顶层摘要），命中词用 «» 包起来
    pub snippet: String,
    /// 原文件体积（字节）
    pub size: u64,
    /// 原文件 mtime，Unix 毫秒时间戳
    pub mtime_unix_ms: i64,
    /// 文件扩展名（不含点，小写），无扩展名是空串
    pub kind: String,
    /// 全文命中查询词区间总数（仅文件名匹配时为 0）
    pub match_count: usize,
    /// 已索引全文的 Unicode 总字符数
    pub total_chars: usize,
    /// 按原文顺序排列的不重叠命中上下文窗口列表（含 `char_offset`、`line`、`page` 定位锚点）
    pub windows: Vec<PreviewWindowOut>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ReadFileChunkOutput {
    /// 本页已索引正文；来自索引快照，不会重新读取原文件
    pub content: String,
    /// 本页从全文第几个 Unicode 字符开始
    pub offset_chars: usize,
    /// 本页实际返回的 Unicode 字符数
    pub returned_chars: usize,
    /// 下一页起点；为 null 时表示已读完
    pub next_offset_chars: Option<usize>,
}

/// 单个已注册根目录的生效策略投影，给 `index_status` 返回给 agent 查看。
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RootConfigOut {
    /// 根目录路径
    pub path: String,
    /// 该根目录实际是否尊重 `.gitignore`
    pub respect_gitignore: bool,
    /// 该根目录是否启用离线 OCR
    pub ocr_enabled: bool,
    /// 该根目录是否读取视频里的字幕和 MP3 的标签；为 `false` 时视频和音频只能按文件名和目录名搜到
    pub media_text_enabled: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IndexStatusOutput {
    /// 索引里的文档总数
    pub num_docs: u64,
    /// 已注册的索引根目录
    pub roots: Vec<String>,
    /// 各根目录各自生效的 `.gitignore` / 离线 OCR 开关
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub root_configs: Vec<RootConfigOut>,
    /// 索引落盘体积（字节）
    pub disk_size_bytes: u64,
    /// 最近一次更新时间，Unix 毫秒时间戳；索引目录异常读不到文件 mtime 时是 null
    pub last_updated_unix_ms: Option<i64>,
    /// 当前生效的索引规则：哪些目录被排除、额外当文本索引的扩展名、单文件体积上限。
    /// 让 agent 明白"为什么某些文件搜不到"（可能被排除或超体积上限挡在索引外）
    pub rules: IndexRulesOut,
}

/// 索引规则的对外投影，对应核心库的 `IndexRules`。只读透出给 agent 看，
/// 让"某些文件因规则没进索引"这类现象有据可查。
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IndexRulesOut {
    /// 索引时排除的目录名列表（这些目录整棵子树都不收录）
    pub exclude_dirs: Vec<String>,
    /// 明确排除的文件扩展名列表（不含点，优先级高于内置/追加白名单）
    #[serde(default)]
    pub exclude_exts: Vec<String>,
    /// 全局路径/文件名忽略模式（兼容 `.gitignore` 语法）
    #[serde(default)]
    pub ignore_patterns: Vec<String>,
    /// 在内置文本类型之外、额外当作文本索引的扩展名（不含点）
    pub extra_text_exts: Vec<String>,
    /// 单文件体积上限（MB），超过的文件不进索引
    pub max_file_mb: u64,
    /// 纯文本/代码/数据文件的独立体积上限（MB）；未设置时跟随 `max_file_mb`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_text_file_mb: Option<u64>,
    /// 超限纯文本/代码/数据文件只索引开头多少 KB（0 表示直接跳过）
    #[serde(default)]
    pub head_only_text_kb: u64,
    /// 是否跳过未下载到本地的云盘占位文件
    #[serde(default)]
    pub skip_cloud_placeholders: bool,
    /// 是否尊重 `.gitignore` 规则（`.dowseignore` 始终生效）
    #[serde(default)]
    pub respect_gitignore: bool,
}

/// 把命中区间标成 «...»，供 agent 直接阅读。区间切片逻辑跟终端染色共用
/// `crate::wrap_highlight_ranges`，只是包裹标记不同。
fn mark_highlights(fragment: &str, ranges: &[Range<usize>]) -> String {
    crate::wrap_highlight_ranges(fragment, ranges, HL_OPEN, HL_CLOSE)
}

/// 把一条命中转成对外结构。`include_score` 只在相关性排序下为真——按 mtime/size
/// 排序时 BM25 分数固定为 0、没有意义，此时把 score 整个省掉（跟 CLI 隐藏分数一致），
/// 而不是回一个会误导 agent 的 0。
fn to_search_hit_out(hit: SearchHit, include_score: bool) -> SearchHitOut {
    SearchHitOut {
        path: hit.path,
        score: include_score.then_some(hit.score),
        snippet: mark_highlights(&hit.snippet, &hit.highlighted),
        kind: hit.ext,
        first_line: hit.first_line,
        first_page: hit.first_page,
    }
}

fn to_multi_search_hit_out(hit: MultiSearchHit) -> MultiSearchHitOut {
    MultiSearchHitOut {
        path: hit.path,
        rrf_score: hit.rrf_score,
        matched_queries: hit.matched_queries,
        snippet: mark_highlights(&hit.snippet, &hit.highlighted),
        kind: hit.ext,
        first_line: hit.first_line,
        first_page: hit.first_page,
    }
}

fn to_query_hit_stat_out(stat: QueryHitStat) -> QueryHitStatOut {
    QueryHitStatOut {
        query: stat.query,
        total_hits: stat.total_hits,
        error: stat.error,
    }
}

fn to_recent_file_hit_out(hit: RecentFileHit) -> RecentFileHitOut {
    RecentFileHitOut {
        path: hit.path,
        ext: hit.ext,
        kind: hit.kind,
        mtime_unix_ms: hit.mtime,
        size: hit.size,
        excerpt: hit.excerpt,
    }
}

/// 把 MCP 的 sort 参数映射到核心库的 [`SortMode`]。
///
/// 对外只暴露 relevance/mtime/size 三档（比核心库的 mtime_desc/mtime_asc/size_desc
/// 精简）：mtime 取"新的在前"（MtimeDesc）、size 取"大的在前"（SizeDesc），是搜索
/// 场景下最符合直觉的方向。未知值直接报参数错误——不像核心库 `SortMode::parse`
/// 那样静默回退到相关性排序，好让 agent 立刻知道值不对，而不是拿到一份"其实没按
/// 它要求排"的结果。
fn parse_sort(raw: Option<&str>) -> Result<SortMode, McpError> {
    match raw {
        None | Some("relevance") => Ok(SortMode::Relevance),
        Some("mtime") => Ok(SortMode::MtimeDesc),
        Some("size") => Ok(SortMode::SizeDesc),
        Some(other) => Err(McpError::invalid_params(
            format!("未知的 sort 值 \"{other}\"，只支持 relevance / mtime / size"),
            None,
        )),
    }
}

fn parse_ext_tokens_named(raw: Option<&str>, field: &str) -> Result<Vec<String>, McpError> {
    match raw {
        Some(raw) => {
            let tokens = crate::clean_ext_tokens(raw.split(','));
            if tokens.is_empty() {
                return Err(McpError::invalid_params(
                    format!(
                        "{field} 传了就至少要有一个有效扩展名（逗号分隔，如 \"md,pdf\"），不需要过滤就整个字段别传"
                    ),
                    None,
                ));
            }
            Ok(tokens)
        }
        None => Ok(Vec::new()),
    }
}

fn parse_ext_tokens(ext: Option<&str>) -> Result<Vec<String>, McpError> {
    parse_ext_tokens_named(ext, "ext")
}

fn parse_exclude_paths(raw: Option<&[String]>) -> Result<Vec<String>, McpError> {
    let Some(items) = raw else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err(McpError::invalid_params(
                "exclude_path 里的目录路径不能为空串",
                None,
            ));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn parse_clean_path_prefix(path_prefix: Option<&str>) -> Result<Option<&str>, McpError> {
    match path_prefix {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(McpError::invalid_params(
                    "path_prefix 传了就必须是非空目录路径（如 \"D:/projects/api\"），不需要限定目录就整个字段别传",
                    None,
                ));
            }
            Ok(Some(trimmed))
        }
        None => Ok(None),
    }
}

fn validate_query_len(query: &str, field_name: &str) -> Result<(), McpError> {
    if query.len() > MAX_QUERY_BYTES {
        return Err(McpError::invalid_params(
            format!(
                "{field_name} 长度不能超过 {MAX_QUERY_BYTES} 字节（当前 {} 字节）",
                query.len()
            ),
            None,
        ));
    }
    Ok(())
}

/// 按 Unicode 字符边界安全截断文本至不超过 `max_chars` 个字符；若截断发生在高亮标记 `«...»` 内部则自动补齐闭合 `»`。
fn truncate_on_char_boundary(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let total_chars = s.chars().count();
    if total_chars <= max_chars {
        return s.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let byte_end = s
        .char_indices()
        .nth(keep)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len());
    let prefix = &s[..byte_end];
    let opens = prefix.chars().filter(|&c| c == '«').count();
    let closes = prefix.chars().filter(|&c| c == '»').count();
    if opens > closes && keep >= 2 {
        let shorter_end = prefix
            .char_indices()
            .nth(keep - 1)
            .map(|(idx, _)| idx)
            .unwrap_or(prefix.len());
        let mut out = String::with_capacity(shorter_end + HL_CLOSE.len() + '…'.len_utf8());
        out.push_str(&prefix[..shorter_end]);
        out.push_str(HL_CLOSE);
        out.push('…');
        out
    } else {
        let mut out = String::with_capacity(byte_end + '…'.len_utf8());
        out.push_str(prefix);
        out.push('…');
        out
    }
}

fn enforce_search_hits_budget(hits: &mut Vec<SearchHitOut>, budget_chars: usize) {
    let total: usize = hits
        .iter()
        .map(|h| h.path.chars().count() + h.snippet.chars().count())
        .sum();
    if total <= budget_chars {
        return;
    }
    let mut total_path_chars: usize = hits.iter().map(|h| h.path.chars().count()).sum();
    while total_path_chars > budget_chars && hits.len() > 1 {
        if let Some(popped) = hits.pop() {
            total_path_chars = total_path_chars.saturating_sub(popped.path.chars().count());
        }
    }
    let snippet_budget = budget_chars.saturating_sub(total_path_chars);
    let per_hit_cap = snippet_budget / hits.len().max(1);
    let mut remaining = snippet_budget;
    for hit in hits.iter_mut() {
        let allow = remaining.min(per_hit_cap);
        hit.snippet = truncate_on_char_boundary(&hit.snippet, allow);
        remaining = remaining.saturating_sub(hit.snippet.chars().count());
    }
}

fn enforce_multi_search_hits_budget(hits: &mut Vec<MultiSearchHitOut>, budget_chars: usize) {
    let total: usize = hits
        .iter()
        .map(|h| h.path.chars().count() + h.snippet.chars().count())
        .sum();
    if total <= budget_chars {
        return;
    }
    let mut total_path_chars: usize = hits.iter().map(|h| h.path.chars().count()).sum();
    while total_path_chars > budget_chars && hits.len() > 1 {
        if let Some(popped) = hits.pop() {
            total_path_chars = total_path_chars.saturating_sub(popped.path.chars().count());
        }
    }
    let snippet_budget = budget_chars.saturating_sub(total_path_chars);
    let per_hit_cap = snippet_budget / hits.len().max(1);
    let mut remaining = snippet_budget;
    for hit in hits.iter_mut() {
        let allow = remaining.min(per_hit_cap);
        hit.snippet = truncate_on_char_boundary(&hit.snippet, allow);
        remaining = remaining.saturating_sub(hit.snippet.chars().count());
    }
}

fn enforce_recent_files_budget(hits: &mut Vec<RecentFileHitOut>, budget_chars: usize) {
    let total: usize = hits
        .iter()
        .map(|h| {
            h.path.chars().count() + h.excerpt.as_deref().map(|e| e.chars().count()).unwrap_or(0)
        })
        .sum();
    if total <= budget_chars {
        return;
    }
    let mut total_path_chars: usize = hits.iter().map(|h| h.path.chars().count()).sum();
    while total_path_chars > budget_chars && hits.len() > 1 {
        if let Some(popped) = hits.pop() {
            total_path_chars = total_path_chars.saturating_sub(popped.path.chars().count());
        }
    }
    let excerpt_budget = budget_chars.saturating_sub(total_path_chars);
    let per_hit_cap = excerpt_budget / hits.len().max(1);
    let mut remaining = excerpt_budget;
    for hit in hits.iter_mut() {
        if let Some(excerpt) = hit.excerpt.take() {
            let allow = remaining.min(per_hit_cap);
            let truncated = truncate_on_char_boundary(&excerpt, allow);
            remaining = remaining.saturating_sub(truncated.chars().count());
            if !truncated.is_empty() {
                hit.excerpt = Some(truncated);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpDocPathVerdict {
    Allowed,
    SensitiveBlocked,
    OutsideRegisteredRoots,
}

fn is_unc_like_str(raw: &str) -> bool {
    let t = raw.trim_start();
    let lower = t.to_ascii_lowercase();
    lower.starts_with(r"\\?\unc\")
        || t.starts_with("//")
        || (t.starts_with(r"\\") && !t.starts_with(r"\\?\"))
}

fn check_mcp_doc_path(doc_path: &str, registered: &[PathBuf]) -> McpDocPathVerdict {
    let trimmed = doc_path.trim();
    let path = Path::new(trimmed);
    if dowse::is_sensitive_path(path) {
        return McpDocPathVerdict::SensitiveBlocked;
    }
    if !registered.is_empty()
        && !registered
            .iter()
            .any(|r| dowse::path_is_same_or_inside(path, r))
    {
        return McpDocPathVerdict::OutsideRegisteredRoots;
    }
    let safe_to_stat = !registered.is_empty() || !is_unc_like_str(trimmed);
    if safe_to_stat
        && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
    {
        match path.canonicalize() {
            Ok(canon) => {
                if dowse::is_sensitive_path(&canon) {
                    return McpDocPathVerdict::SensitiveBlocked;
                }
                if !registered.is_empty()
                    && !registered
                        .iter()
                        .any(|r| dowse::path_is_same_or_inside(&canon, r))
                {
                    return McpDocPathVerdict::OutsideRegisteredRoots;
                }
            }
            Err(_) => return McpDocPathVerdict::OutsideRegisteredRoots,
        }
    }
    McpDocPathVerdict::Allowed
}

fn sensitive_path_blocked_result(path: &str) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "error": "sensitive_path_blocked",
        "message": format!("出于安全策略，凭据与私钥类路径已被 Dowse 敏感防火墙隔离：{path}"),
        "hint": "Dowse 绝不向 MCP 暴露 .env*（除 .env.example 等模板）、.ssh、.aws、.kube、私钥与凭据文件",
    }))
}

fn path_not_found_result(path: &str) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "error": "path_not_found",
        "message": format!("索引里找不到这个路径：{path}"),
        "hint": "文件可能已被删除、改名，或改动后索引还没重新收录；可以先用 search 重新定位",
    }))
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 30,
    }
}

/// Howard Hinnant `days_from_civil`：公历 `(year, month, day)` -> UTC 00:00:00.000 的 Unix 毫秒时间戳。
fn civil_date_to_utc_ms(year: i64, month: u32, day: u32) -> i64 {
    let m = month as i64;
    let d = day as i64;
    let y = if m <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * MS_PER_DAY
}

fn parse_relative_duration_ms(s: &str) -> Option<Result<i64, String>> {
    if s.len() < 2 {
        return None;
    }
    let last = *s.as_bytes().last()?;
    let unit_ms = match last.to_ascii_lowercase() {
        b's' => MS_PER_SEC,
        b'm' => MS_PER_MIN,
        b'h' => MS_PER_HOUR,
        b'd' => MS_PER_DAY,
        b'w' => MS_PER_WEEK,
        _ => return None,
    };
    let num_part = &s[..s.len() - 1];
    if num_part.is_empty()
        || !num_part
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))
    {
        return None;
    }
    let value: f64 = match num_part.parse() {
        Ok(v) => v,
        Err(_) => return Some(Err(format!("相对时长 \"{s}\" 的数字部分无法解析"))),
    };
    if !value.is_finite() || value <= 0.0 {
        return Some(Err(format!(
            "相对时长 \"{s}\" 必须是正数（如 \"15m\"、\"2h\"、\"7d\"、\"2w\"）"
        )));
    }
    let scaled = (value * unit_ms as f64).round();
    if scaled <= 0.0 || scaled >= i64::MAX as f64 {
        return Some(Err(format!("相对时长 \"{s}\" 超出合理时间范围")));
    }
    Some(Ok(scaled as i64))
}

fn parse_calendar_date_bounds_ms(s: &str) -> Option<Result<(i64, i64), String>> {
    let parts: Vec<&str> = s.split('-').collect();
    if !matches!(parts.len(), 2 | 3) || parts[0].len() != 4 {
        return None;
    }
    if !parts
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let year: i64 = match parts[0].parse() {
        Ok(v) => v,
        Err(_) => return Some(Err(format!("日期 \"{s}\" 的年份无法解析"))),
    };
    let month: u32 = match parts[1].parse() {
        Ok(v) => v,
        Err(_) => return Some(Err(format!("日期 \"{s}\" 的月份无法解析"))),
    };
    if !(1..=12).contains(&month) {
        return Some(Err(format!("日期 \"{s}\" 的月份必须在 1..=12 之间")));
    }
    let dim = days_in_month(year, month);
    let (day, has_day) = if parts.len() == 3 {
        let d: u32 = match parts[2].parse() {
            Ok(v) => v,
            Err(_) => return Some(Err(format!("日期 \"{s}\" 的日无法解析"))),
        };
        if !(1..=dim).contains(&d) {
            return Some(Err(format!("日期 \"{s}\" 的日必须在 1..={dim} 之间")));
        }
        (d, true)
    } else {
        (1, false)
    };

    let start_ms = civil_date_to_utc_ms(year, month, day);
    let next_ms = if has_day {
        start_ms + MS_PER_DAY
    } else {
        let (ny, nm) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        civil_date_to_utc_ms(ny, nm, 1)
    };
    Some(Ok((start_ms, next_ms)))
}

fn parse_rfc3339_ms(s: &str) -> Option<Result<i64, String>> {
    let sep_idx = s.find(['T', 't', ' '])?;
    let date_part = &s[..sep_idx];
    let rest = &s[sep_idx + 1..];
    if date_part.split('-').count() != 3 {
        return None;
    }
    let (day_start_ms, _) = match parse_calendar_date_bounds_ms(date_part)? {
        Ok(bounds) => bounds,
        Err(e) => return Some(Err(e)),
    };

    let (time_part, tz_offset_ms): (&str, i64) =
        if let Some(t) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
            (t, 0)
        } else if let Some(tz_pos) = rest.rfind(['+', '-']) {
            let sign: i64 = if rest.as_bytes()[tz_pos] == b'+' {
                1
            } else {
                -1
            };
            let tz_raw = &rest[tz_pos + 1..];
            let (tz_h_str, tz_m_str) = if let Some((h, m)) = tz_raw.split_once(':') {
                (h, m)
            } else if tz_raw.len() == 4 && tz_raw.bytes().all(|b| b.is_ascii_digit()) {
                (&tz_raw[..2], &tz_raw[2..])
            } else {
                return Some(Err(format!(
                    "RFC3339 时间戳 \"{s}\" 的时区偏移格式无效（示例：Z 或 +08:00）"
                )));
            };
            let Ok(tz_h) = tz_h_str.parse::<u32>() else {
                return Some(Err(format!("RFC3339 时间戳 \"{s}\" 的时区小时无效")));
            };
            let Ok(tz_m) = tz_m_str.parse::<u32>() else {
                return Some(Err(format!("RFC3339 时间戳 \"{s}\" 的时区分钟无效")));
            };
            if tz_h > 23 || tz_m > 59 {
                return Some(Err(format!("RFC3339 时间戳 \"{s}\" 的时区偏移超出范围")));
            }
            (
                &rest[..tz_pos],
                sign * ((tz_h as i64) * MS_PER_HOUR + (tz_m as i64) * MS_PER_MIN),
            )
        } else {
            return Some(Err(format!(
                "RFC3339 时间戳 \"{s}\" 缺少时区后缀（如 Z 或 +08:00）"
            )));
        };

    let (hms_part, frac_ms) = if let Some((hms, frac)) = time_part.split_once('.') {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return Some(Err(format!("RFC3339 时间戳 \"{s}\" 的毫秒小数部分无效")));
        }
        let mut ms_val = 0i64;
        for i in 0..3 {
            let digit = frac
                .as_bytes()
                .get(i)
                .map(|b| (b - b'0') as i64)
                .unwrap_or(0);
            ms_val = ms_val * 10 + digit;
        }
        (hms, ms_val)
    } else {
        (time_part, 0)
    };

    let hms: Vec<&str> = hms_part.split(':').collect();
    if hms.len() != 3
        || !hms
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some(Err(format!(
            "RFC3339 时间戳 \"{s}\" 的时分秒部分必须是 HH:MM:SS"
        )));
    }
    let hour: u32 = hms[0].parse().unwrap_or(99);
    let minute: u32 = hms[1].parse().unwrap_or(99);
    let second: u32 = hms[2].parse().unwrap_or(99);
    if hour > 23 || minute > 59 || second > 60 {
        return Some(Err(format!("RFC3339 时间戳 \"{s}\" 的时分秒超出有效范围")));
    }

    let local_ms = day_start_ms
        + (hour as i64) * MS_PER_HOUR
        + (minute as i64) * MS_PER_MIN
        + (second.min(59) as i64) * MS_PER_SEC
        + frac_ms;
    Some(Ok(local_ms - tz_offset_ms))
}

/// 解析 `recent_files` 的 `since` / `until` 时间边界为 Unix 毫秒时间戳。
///
/// 支持：
/// 1. 相对当前时间的时长：`"15m"`、`"30m"`、`"2h"`、`"24h"`、`"7d"`、`"30d"`、`"2w"`（`<正数><s|m|h|d|w>`）；
/// 2. 日历日期：`"YYYY-MM-DD"` 或 `"YYYY-MM"`（`since` 取起点 `00:00:00.000Z`，`until` 取末刻 `23:59:59.999Z`）；
/// 3. RFC3339 时间戳（如 `"2026-03-15T10:20:30Z"`、`"2026-03-15T18:20:30+08:00"`）；
/// 4. 非负 Unix 毫秒整数（如 `"1700000000000"`）。
fn parse_flexible_time_ms(
    field_name: &str,
    raw: &str,
    is_until: bool,
    now_ms: i64,
) -> Result<i64, McpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(McpError::invalid_params(
            format!(
                "{field_name} 不能为空；支持相对时长（如 \"15m\"/\"2h\"/\"7d\"/\"2w\"）、日期（\"YYYY-MM-DD\"/\"YYYY-MM\"）、RFC3339 或 Unix 毫秒整数"
            ),
            None,
        ));
    }

    if let Some(rel_res) = parse_relative_duration_ms(trimmed) {
        return match rel_res {
            Ok(dur_ms) => Ok(now_ms.saturating_sub(dur_ms)),
            Err(msg) => Err(McpError::invalid_params(
                format!("{field_name} 参数无效：{msg}"),
                None,
            )),
        };
    }

    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return trimmed.parse::<i64>().map_err(|_| {
            McpError::invalid_params(
                format!("{field_name} 的 Unix 毫秒时间戳 \"{trimmed}\" 超出 i64 范围"),
                None,
            )
        });
    }

    if let Some(rfc_res) = parse_rfc3339_ms(trimmed) {
        return rfc_res.map_err(|msg| {
            McpError::invalid_params(format!("{field_name} 参数无效：{msg}"), None)
        });
    }

    if let Some(date_res) = parse_calendar_date_bounds_ms(trimmed) {
        return match date_res {
            Ok((start_ms, next_ms)) => Ok(if is_until { next_ms - 1 } else { start_ms }),
            Err(msg) => Err(McpError::invalid_params(
                format!("{field_name} 参数无效：{msg}"),
                None,
            )),
        };
    }

    Err(McpError::invalid_params(
        format!(
            "无法解析 {field_name} 值 \"{trimmed}\"；支持相对时长（如 \"15m\"、\"2h\"、\"7d\"、\"2w\"）、日期（\"YYYY-MM-DD\" 或 \"YYYY-MM\"）、RFC3339（如 \"2026-03-15T10:00:00Z\"）或 Unix 毫秒整数"
        ),
        None,
    ))
}

fn to_preview_output(detail: PreviewDetail) -> PreviewOutput {
    let mut windows: Vec<PreviewWindowOut> = Vec::with_capacity(detail.windows.len());
    let mut used_chars = 0usize;
    for w in detail.windows {
        let marked = mark_highlights(&w.snippet, &w.highlighted);
        let win_chars = marked.chars().count();
        if windows.is_empty() {
            let capped = truncate_on_char_boundary(&marked, MAX_PREVIEW_TOTAL_CHARS);
            used_chars = capped.chars().count();
            windows.push(PreviewWindowOut {
                snippet: capped,
                char_offset: w.char_offset,
                line: w.line,
                page: w.page,
            });
        } else if used_chars.saturating_add(win_chars) <= MAX_PREVIEW_TOTAL_CHARS {
            used_chars += win_chars;
            windows.push(PreviewWindowOut {
                snippet: marked,
                char_offset: w.char_offset,
                line: w.line,
                page: w.page,
            });
        } else {
            break;
        }
    }
    let snippet = windows
        .first()
        .map(|w| w.snippet.clone())
        .unwrap_or_default();
    PreviewOutput {
        snippet,
        size: detail.size,
        mtime_unix_ms: detail.mtime,
        kind: detail.ext,
        match_count: detail.match_count,
        total_chars: detail.total_chars,
        windows,
    }
}

fn to_index_status_output(status: IndexStatus) -> IndexStatusOutput {
    let last_updated_unix_ms = status.last_updated.and_then(|t| {
        t.duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis() as i64)
    });
    let root_configs = status
        .roots
        .iter()
        .map(|p| {
            let opts = status.root_options.get(p).copied().unwrap_or_default();
            RootConfigOut {
                path: p.display().to_string(),
                respect_gitignore: opts.effective_respect_gitignore(&status.rules),
                ocr_enabled: opts.effective_ocr_enabled(),
                media_text_enabled: opts.effective_media_text_enabled(),
            }
        })
        .collect();
    IndexStatusOutput {
        num_docs: status.num_docs,
        roots: status
            .roots
            .into_iter()
            .map(|p| p.display().to_string())
            .collect(),
        root_configs,
        disk_size_bytes: status.disk_size_bytes,
        last_updated_unix_ms,
        rules: IndexRulesOut {
            exclude_dirs: status.rules.exclude_dirs,
            exclude_exts: status.rules.exclude_exts,
            ignore_patterns: status.rules.ignore_patterns,
            extra_text_exts: status.rules.extra_text_exts,
            max_file_mb: status.rules.max_file_mb,
            max_text_file_mb: status.rules.max_text_file_mb,
            head_only_text_kb: status.rules.head_only_text_kb,
            skip_cloud_placeholders: status.rules.skip_cloud_placeholders,
            respect_gitignore: status.rules.respect_gitignore,
        },
    }
}

/// 索引打不开（不存在/损坏/schema 版本不对）时统一的工具级错误：
/// 一句人话 + 一句建库指引。
///
/// 特意用 `CallToolResult::structured_error`（工具级错误，`isError: true`）
/// 而不是 `Err(McpError)`（协议级错误）：请求本身没问题，是索引状态的问题，
/// 协议级错误在很多 MCP 客户端里会被不透明地渲染成"internal error"，agent
/// 看不到具体文案；工具级错误的 content/structured_content 才是 agent 真正
/// 能读到、能据此决定"提示用户先建库"的地方。见 docs/DESIGN-M5-MCP.md 第五节。
fn index_unavailable_result(err: &anyhow::Error) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "error": "index_unavailable",
        "message": format!("索引不可用：{err}"),
        "hint": "先用 `dowse index <目录>` 建一次索引；若是升级后版本不符，用 `dowse roots rebuild` 重建全部已注册目录",
    }))
}

/// 缓存的只读 `Searcher` 条目：绑定 `(index_dir, active_dir)` 并追踪最近访问时间。
/// - 同一激活代际内的增量提交只需调轻量 `searcher.reload()`，无需重复 mmap 整个索引；
/// - 发生全量代际重建（`active_generation` 切换）或桌面端存储目录迁移（`index_dir` 变化）时，
///   先将缓存置 `None` 并立即丢弃旧句柄释放旧代际 Windows mmap 锁，再打开新代际；
/// - 空闲超过 `SEARCHER_IDLE_TTL`（45s）且无在途查询持有引用时，由后台轻量巡检自动置 `None` 卸载 mmap 句柄。
struct CachedSearcher {
    index_dir: PathBuf,
    active_dir: PathBuf,
    searcher: Arc<Searcher>,
    last_used: Instant,
}

/// rmcp 3 为 MRTR 引入了 `CallToolResponse`，`Json<T>` 的转换结果也因此
/// 从 `CallToolResult` 变成了 `CallToolResponse`。这里的工具都是同步完成的
/// 只读工具，因此只接受 `Complete` 分支，并保持工具路由的返回类型为
/// `CallToolResult`。
fn json_tool_result<T>(value: T) -> Result<CallToolResult, McpError>
where
    T: Serialize + JsonSchema + 'static,
{
    match Json(value).into_call_tool_result()? {
        CallToolResponse::Complete(result) => Ok(result),
        _ => Err(McpError::internal_error(
            "JSON 工具结果不应产生 MRTR 中间响应",
            None,
        )),
    }
}

#[derive(Clone)]
enum IndexDirSource {
    /// 固定路径（单元测试与 `DOWSE_INDEX_DIR` 覆盖）。
    Pinned(PathBuf),
    /// 每次请求前从默认数据目录的 `config.json` 动态解析，跟随桌面端的存储迁移。
    ConfigDataDir(PathBuf),
}

#[derive(Clone)]
pub struct DowseMcpServer {
    source: IndexDirSource,
    searcher_cache: Arc<Mutex<Option<CachedSearcher>>>,
    reload_lock: Arc<Mutex<()>>,
    reaper_started: Arc<AtomicBool>,
    prompt_router: PromptRouter<Self>,
}

impl DowseMcpServer {
    pub fn new(index_dir: PathBuf) -> Self {
        let server = Self {
            source: IndexDirSource::Pinned(index_dir),
            searcher_cache: Arc::new(Mutex::new(None)),
            reload_lock: Arc::new(Mutex::new(())),
            reaper_started: Arc::new(AtomicBool::new(false)),
            prompt_router: Self::prompt_router(),
        };
        server.ensure_idle_reaper_spawned();
        server
    }

    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        let server = Self {
            source: IndexDirSource::ConfigDataDir(data_dir),
            searcher_cache: Arc::new(Mutex::new(None)),
            reload_lock: Arc::new(Mutex::new(())),
            reaper_started: Arc::new(AtomicBool::new(false)),
            prompt_router: Self::prompt_router(),
        };
        server.ensure_idle_reaper_spawned();
        server
    }

    fn resolve_index_dir(&self) -> Result<PathBuf, CallToolResult> {
        match &self.source {
            IndexDirSource::Pinned(path) => Ok(path.clone()),
            IndexDirSource::ConfigDataDir(data_dir) => dowse::try_resolve_index_dir(data_dir)
                .map_err(|err| {
                    self.clear_cache();
                    index_unavailable_result(&err)
                }),
        }
    }

    fn clear_cache(&self) {
        let old = self
            .searcher_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        drop(old);
    }

    fn evict_if_idle(cache: &Mutex<Option<CachedSearcher>>, ttl: Duration) -> bool {
        let evicted = {
            let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            let should_evict = guard.as_ref().is_some_and(|entry| {
                entry.last_used.elapsed() >= ttl && Arc::strong_count(&entry.searcher) == 1
            });
            if should_evict { guard.take() } else { None }
        };
        let was_evicted = evicted.is_some();
        drop(evicted);
        was_evicted
    }

    fn ensure_idle_reaper_spawned(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.reaper_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak_cache = Arc::downgrade(&self.searcher_cache);
        handle.spawn(async move {
            let mut ticker = tokio::time::interval(SEARCHER_REAP_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let Some(cache) = weak_cache.upgrade() else {
                    break;
                };
                let _ = Self::evict_if_idle(&cache, SEARCHER_IDLE_TTL);
                drop(cache);
            }
        });
    }

    /// 按 `(index_dir, active_tantivy_dir)` 复用缓存的 `Arc<Searcher>` 并执行轻量 `reload()`；
    /// 慢路径由 `reload_lock` 串行化：代际或目录变化时先清空并 drop 旧 `Arc<Searcher>`（立即释放
    /// 旧代 Windows mmap 句柄），再打开新代际并二次复核 `active_tantivy_dir` 一致才写入缓存，
    /// 彻底杜绝并发双读 `meta.json` 导致的慢线程旧代倒退覆盖。
    fn acquire_searcher(&self, index_dir: &Path) -> Result<Arc<Searcher>, CallToolResult> {
        let active_dir = match dowse::active_tantivy_dir(index_dir) {
            Ok(dir) => dir,
            Err(e) => {
                self.clear_cache();
                return Err(index_unavailable_result(&e));
            }
        };

        let cached = {
            let mut guard = self
                .searcher_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.as_mut()
                && entry.index_dir == index_dir
                && entry.active_dir == active_dir
            {
                entry.last_used = Instant::now();
                Some(Arc::clone(&entry.searcher))
            } else {
                None
            }
        };

        if let Some(searcher) = cached
            && searcher.reload().is_ok()
        {
            return Ok(searcher);
        }

        let _reload_guard = self.reload_lock.lock().unwrap_or_else(|p| p.into_inner());
        for _attempt in 0..2 {
            let target_active_dir = match dowse::active_tantivy_dir(index_dir) {
                Ok(dir) => dir,
                Err(e) => {
                    self.clear_cache();
                    return Err(index_unavailable_result(&e));
                }
            };

            let (reusable, stale_to_drop) = {
                let mut guard = self
                    .searcher_cache
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if let Some(entry) = guard.as_mut() {
                    if entry.index_dir == index_dir && entry.active_dir == target_active_dir {
                        entry.last_used = Instant::now();
                        (Some(Arc::clone(&entry.searcher)), None)
                    } else {
                        (None, guard.take())
                    }
                } else {
                    (None, None)
                }
            };
            drop(stale_to_drop);

            if let Some(searcher) = reusable {
                if searcher.reload().is_ok() {
                    return Ok(searcher);
                }
                self.clear_cache();
            }

            let fresh = Arc::new(Searcher::open_manual_reload(index_dir).map_err(|e| {
                self.clear_cache();
                index_unavailable_result(&e)
            })?);

            if let Ok(confirmed_active_dir) = dowse::active_tantivy_dir(index_dir)
                && confirmed_active_dir == target_active_dir
            {
                self.ensure_idle_reaper_spawned();
                let mut guard = self
                    .searcher_cache
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                *guard = Some(CachedSearcher {
                    index_dir: index_dir.to_path_buf(),
                    active_dir: confirmed_active_dir,
                    searcher: Arc::clone(&fresh),
                    last_used: Instant::now(),
                });
                return Ok(fresh);
            }
        }

        // 连续两次打开期间恰逢后台连续代际翻转：直接返回最后一次打开的只读句柄而不污染缓存。
        Ok(Arc::new(Searcher::open_manual_reload(index_dir).map_err(
            |e| {
                self.clear_cache();
                index_unavailable_result(&e)
            },
        )?))
    }
}

#[tool_router]
impl DowseMcpServer {
    #[tool(
        description = "在本地 Tantivy BM25 词法全文 + 离线截图/PDF OCR 索引里搜索（非向量语义检索），返回命中列表；命中词用 «» 标出。当检索概念存在中英文同义词、多种术语或缩写时，推荐优先调用 `multi_search` 一次并发融合多路同义词；单路精确过滤或需按 mtime/size 排序翻页时用本工具。查询串宜用精炼关键词、错误码或大写 OR 组（如 `限流 OR rate limit`），支持中文文件名全拼/首字母检索、空格或逗号分隔多标签（AND）、\"短语\"，以及内联操作符 text:/content:、path:、mtime:>YYYY-MM-DD、size:<10mb、NOT/-词。限定文件夹请传 path_prefix 参数；ext 按扩展名过滤（逗号分隔）。",
        output_schema = schema_for_output::<SearchOutput>(),
        annotations(title = "全文搜索", read_only_hint = true)
    )]
    async fn search(
        &self,
        Parameters(SearchParams {
            query,
            limit,
            offset,
            ext,
            exclude_ext,
            path_prefix,
            exclude_path,
            sort,
        }): Parameters<SearchParams>,
    ) -> Result<CallToolResult, McpError> {
        if query.trim().is_empty() {
            return Err(McpError::invalid_params("query 不能为空", None));
        }
        validate_query_len(&query, "query")?;
        let limit = limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
        if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
            return Err(McpError::invalid_params(
                format!("limit 必须在 1..={MAX_SEARCH_LIMIT} 之间"),
                None,
            ));
        }
        let offset = offset.unwrap_or(0);
        if offset > MAX_SEARCH_OFFSET {
            return Err(McpError::invalid_params(
                format!("offset 不能大于 {MAX_SEARCH_OFFSET}"),
                None,
            ));
        }
        let sort_mode = parse_sort(sort.as_deref())?;
        let ext_tokens = parse_ext_tokens(ext.as_deref())?;
        let exclude_ext_tokens = parse_ext_tokens_named(exclude_ext.as_deref(), "exclude_ext")?;
        let clean_path_prefix = parse_clean_path_prefix(path_prefix.as_deref())?.map(str::to_owned);
        let exclude_path_tokens = parse_exclude_paths(exclude_path.as_deref())?;

        let this = self.clone();
        tokio::task::spawn_blocking(move || -> Result<CallToolResult, McpError> {
            let ext_refs: Vec<&str> = ext_tokens.iter().map(String::as_str).collect();
            let ext_group = (!ext_refs.is_empty()).then_some(ext_refs.as_slice());
            let exclude_ext_refs: Vec<&str> =
                exclude_ext_tokens.iter().map(String::as_str).collect();
            let exclude_exts =
                (!exclude_ext_refs.is_empty()).then_some(exclude_ext_refs.as_slice());
            let exclude_path_refs: Vec<&str> =
                exclude_path_tokens.iter().map(String::as_str).collect();
            let exclude_paths =
                (!exclude_path_refs.is_empty()).then_some(exclude_path_refs.as_slice());

            let index_dir = match this.resolve_index_dir() {
                Ok(dir) => dir,
                Err(tool_error) => return Ok(tool_error),
            };
            let searcher = match this.acquire_searcher(&index_dir) {
                Ok(s) => s,
                Err(tool_error) => return Ok(tool_error),
            };
            let page = searcher
                .search_paged_with_filters(
                    &query,
                    limit,
                    offset,
                    sort_mode,
                    SearchFilters {
                        ext_group,
                        exclude_exts,
                        path_prefix: clean_path_prefix.as_deref(),
                        exclude_paths,
                    },
                )
                .map_err(|e| McpError::invalid_params(format!("查询语法有问题：{e}"), None))?;

            // 只有相关性排序下 BM25 分数才有意义；mtime/size 排序时不带 score。
            let include_score = sort_mode == SortMode::Relevance;
            let registered = dowse::registered_roots(&index_dir).unwrap_or_default();
            let raw_page_count = page.hits.len();
            let mut hits: Vec<SearchHitOut> = page
                .hits
                .into_iter()
                .filter(|hit| {
                    check_mcp_doc_path(&hit.path, &registered) == McpDocPathVerdict::Allowed
                })
                .map(|hit| to_search_hit_out(hit, include_score))
                .collect();
            let removed_count = raw_page_count.saturating_sub(hits.len());
            let total_hits = page.total.saturating_sub(removed_count);
            enforce_search_hits_budget(&mut hits, MAX_TOOL_TEXT_BUDGET_CHARS);
            json_tool_result(SearchOutput {
                hits,
                total_hits,
                total_docs: searcher.num_docs(),
            })
        })
        .await
        .map_err(|e| McpError::internal_error(format!("检索任务执行异常：{e}"), None))?
    }

    #[tool(
        description = "多路同义词并行检索 + 倒数排名融合（Reciprocal Rank Fusion, RRF）：一次调用并发执行 1..=10 组中英文双语、近义词、缩写或文件名拼音首字母子查询（如 `[\"报销 差旅\", \"reimbursement\", \"住宿标准\", \"bxgf\"]`），无需向量模型即可把同时命中多路表述的高置信文档排到榜首，并返回每条结果命中的子查询列表（`matched_queries`）及各路总命中数（`per_query_totals`）。探索性检索或不确定用户文档措辞时请优先使用本工具。",
        output_schema = schema_for_output::<MultiSearchOutput>(),
        annotations(title = "多路同义词 RRF 融合搜索", read_only_hint = true)
    )]
    async fn multi_search(
        &self,
        Parameters(MultiSearchParams {
            queries,
            limit,
            ext,
            exclude_ext,
            path_prefix,
            exclude_path,
        }): Parameters<MultiSearchParams>,
    ) -> Result<CallToolResult, McpError> {
        if queries.is_empty() || queries.len() > MAX_MULTI_SEARCH_QUERIES {
            return Err(McpError::invalid_params(
                format!(
                    "queries 数量必须在 1..={MAX_MULTI_SEARCH_QUERIES} 之间，当前为 {}",
                    queries.len()
                ),
                None,
            ));
        }
        if queries.iter().all(|q| q.trim().is_empty()) {
            return Err(McpError::invalid_params(
                "queries 至少要包含 1 个非空查询词",
                None,
            ));
        }
        for (idx, q) in queries.iter().enumerate() {
            validate_query_len(q, &format!("queries[{idx}]"))?;
        }
        let limit = limit.unwrap_or(DEFAULT_MULTI_SEARCH_LIMIT);
        if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
            return Err(McpError::invalid_params(
                format!("limit 必须在 1..={MAX_SEARCH_LIMIT} 之间"),
                None,
            ));
        }
        let ext_tokens = parse_ext_tokens(ext.as_deref())?;
        let exclude_ext_tokens = parse_ext_tokens_named(exclude_ext.as_deref(), "exclude_ext")?;
        let clean_path_prefix = parse_clean_path_prefix(path_prefix.as_deref())?.map(str::to_owned);
        let exclude_path_tokens = parse_exclude_paths(exclude_path.as_deref())?;

        let this = self.clone();
        tokio::task::spawn_blocking(move || -> Result<CallToolResult, McpError> {
            let ext_refs: Vec<&str> = ext_tokens.iter().map(String::as_str).collect();
            let ext_group = (!ext_refs.is_empty()).then_some(ext_refs.as_slice());
            let exclude_ext_refs: Vec<&str> =
                exclude_ext_tokens.iter().map(String::as_str).collect();
            let exclude_exts =
                (!exclude_ext_refs.is_empty()).then_some(exclude_ext_refs.as_slice());
            let exclude_path_refs: Vec<&str> =
                exclude_path_tokens.iter().map(String::as_str).collect();
            let exclude_paths =
                (!exclude_path_refs.is_empty()).then_some(exclude_path_refs.as_slice());

            let index_dir = match this.resolve_index_dir() {
                Ok(dir) => dir,
                Err(tool_error) => return Ok(tool_error),
            };
            let searcher = match this.acquire_searcher(&index_dir) {
                Ok(s) => s,
                Err(tool_error) => return Ok(tool_error),
            };
            let fused = searcher
                .multi_search_rrf_with_filters(
                    &queries,
                    limit,
                    SearchFilters {
                        ext_group,
                        exclude_exts,
                        path_prefix: clean_path_prefix.as_deref(),
                        exclude_paths,
                    },
                )
                .map_err(|e| McpError::invalid_params(format!("多路查询失败：{e}"), None))?;

            let registered = dowse::registered_roots(&index_dir).unwrap_or_default();
            let raw_hit_count = fused.hits.len();
            let mut hits: Vec<MultiSearchHitOut> = fused
                .hits
                .into_iter()
                .filter(|hit| {
                    check_mcp_doc_path(&hit.path, &registered) == McpDocPathVerdict::Allowed
                })
                .map(to_multi_search_hit_out)
                .collect();
            let removed_count = raw_hit_count.saturating_sub(hits.len());
            enforce_multi_search_hits_budget(&mut hits, MAX_TOOL_TEXT_BUDGET_CHARS);
            json_tool_result(MultiSearchOutput {
                hits,
                per_query_totals: fused
                    .per_query_totals
                    .into_iter()
                    .map(to_query_hit_stat_out)
                    .collect(),
                unique_candidates: fused.unique_candidates.saturating_sub(removed_count),
                total_docs: searcher.num_docs(),
            })
        })
        .await
        .map_err(|e| McpError::internal_error(format!("检索任务执行异常：{e}"), None))?
    }

    #[tool(
        description = "零关键词按修改时间从新到旧浏览近期文件与最新截图（含离线 OCR 文字摘录）。无需猜测任何搜索词即可在毫秒级回答“看看我刚保存的报错截图”或“总结我本周修改过的文档/表格/PDF”：`since` / `until` 支持相对时长（`\"15m\"`、`\"2h\"`、`\"24h\"`、`\"7d\"`、`\"30d\"`、`\"2w\"`）、日期（`\"YYYY-MM-DD\"` / `\"YYYY-MM\"`）与 RFC3339；`kind=\"image\"` 专看截图/图片及其 OCR 文字，`kind=\"text\"` 专看文档/代码/PDF/Office；`include_excerpt`（默认 true）直接返回前 360 字正文或 OCR 摘录。",
        output_schema = schema_for_output::<RecentFilesOutput>(),
        annotations(title = "近期文件时间线与最新截图读取", read_only_hint = true)
    )]
    async fn recent_files(
        &self,
        Parameters(RecentFilesParams {
            since,
            until,
            ext,
            kind,
            path_prefix,
            limit,
            offset,
            include_excerpt,
        }): Parameters<RecentFilesParams>,
    ) -> Result<CallToolResult, McpError> {
        let limit = limit.unwrap_or(DEFAULT_RECENT_LIMIT);
        if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
            return Err(McpError::invalid_params(
                format!("limit 必须在 1..={MAX_SEARCH_LIMIT} 之间"),
                None,
            ));
        }
        let offset = offset.unwrap_or(0);
        if offset > MAX_SEARCH_OFFSET {
            return Err(McpError::invalid_params(
                format!("offset 不能大于 {MAX_SEARCH_OFFSET}"),
                None,
            ));
        }

        let now_ms = current_unix_ms();
        let since_unix_ms = match since.as_deref() {
            Some(raw) => Some(parse_flexible_time_ms("since", raw, false, now_ms)?),
            None => None,
        };
        let until_unix_ms = match until.as_deref() {
            Some(raw) => Some(parse_flexible_time_ms("until", raw, true, now_ms)?),
            None => None,
        };
        if let (Some(s), Some(u)) = (since_unix_ms, until_unix_ms)
            && s > u
        {
            return Err(McpError::invalid_params(
                format!("since ({s}) 不能晚于 until ({u})"),
                None,
            ));
        }

        let normalized_kind: Option<String> = match kind.as_deref() {
            Some(raw) => {
                let k = raw.trim().to_ascii_lowercase();
                match k.as_str() {
                    "image" | "text" | "video" | "audio" => Some(k),
                    "all" => None,
                    _ => {
                        return Err(McpError::invalid_params(
                            format!(
                                "未知的 kind 值 \"{raw}\"，只支持 \"image\" / \"text\" / \"video\" / \"audio\" / \"all\"（或省略）"
                            ),
                            None,
                        ));
                    }
                }
            }
            None => None,
        };

        let ext_tokens = parse_ext_tokens(ext.as_deref())?;
        let clean_path_prefix = parse_clean_path_prefix(path_prefix.as_deref())?.map(str::to_owned);
        let excerpt_chars = if include_excerpt.unwrap_or(true) {
            DEFAULT_RECENT_EXCERPT_CHARS
        } else {
            0
        };

        let this = self.clone();
        tokio::task::spawn_blocking(move || -> Result<CallToolResult, McpError> {
            let ext_refs: Vec<&str> = ext_tokens.iter().map(String::as_str).collect();
            let ext_group = (!ext_refs.is_empty()).then_some(ext_refs.as_slice());

            let index_dir = match this.resolve_index_dir() {
                Ok(dir) => dir,
                Err(tool_error) => return Ok(tool_error),
            };
            let searcher = match this.acquire_searcher(&index_dir) {
                Ok(s) => s,
                Err(tool_error) => return Ok(tool_error),
            };
            let page = searcher
                .recent_files(&RecentFilesOptions {
                    since_unix_ms,
                    until_unix_ms,
                    ext_group,
                    kind: normalized_kind.as_deref(),
                    path_prefix: clean_path_prefix.as_deref(),
                    limit,
                    offset,
                    excerpt_chars,
                })
                .map_err(|e| McpError::invalid_params(format!("时间线查询参数错误：{e}"), None))?;

            let registered = dowse::registered_roots(&index_dir).unwrap_or_default();
            let raw_page_count = page.hits.len();
            let mut hits: Vec<RecentFileHitOut> = page
                .hits
                .into_iter()
                .filter(|hit| {
                    check_mcp_doc_path(&hit.path, &registered) == McpDocPathVerdict::Allowed
                })
                .map(to_recent_file_hit_out)
                .collect();
            let removed_count = raw_page_count.saturating_sub(hits.len());
            let total_hits = page.total.saturating_sub(removed_count);
            enforce_recent_files_budget(&mut hits, MAX_TOOL_TEXT_BUDGET_CHARS);
            json_tool_result(RecentFilesOutput {
                hits,
                total_hits,
                total_docs: searcher.num_docs(),
            })
        })
        .await
        .map_err(|e| McpError::internal_error(format!("检索任务执行异常：{e}"), None))?
    }

    #[tool(
        description = "提取某个文件在索引里命中查询词的多窗口上下文（每窗约 1200 字，默认最多返回 8 个不重叠命中窗口，上限 24），每个窗口附带精确的 `char_offset`（可直接传给 `read_file_chunk` 的 `offset_chars` 参数零浪费直跳该段，免去从头翻大 PDF/长文档）、源码 `line` 行号或 PDF `page` 页码，同时返回全文 `match_count`、`total_chars` 及文件大小/修改时间/类型。",
        output_schema = schema_for_output::<PreviewOutput>(),
        annotations(title = "多窗口文件预览与定位锚点", read_only_hint = true)
    )]
    async fn preview(
        &self,
        Parameters(PreviewParams {
            path,
            query,
            max_windows,
        }): Parameters<PreviewParams>,
    ) -> Result<CallToolResult, McpError> {
        if path.trim().is_empty() {
            return Err(McpError::invalid_params("path 不能为空", None));
        }
        if dowse::is_sensitive_path(std::path::Path::new(path.trim())) {
            return Ok(sensitive_path_blocked_result(&path));
        }
        if query.trim().is_empty() {
            return Err(McpError::invalid_params("query 不能为空", None));
        }
        validate_query_len(&query, "query")?;
        let max_windows = max_windows.unwrap_or(DEFAULT_PREVIEW_WINDOWS);
        if !(1..=MAX_PREVIEW_WINDOWS).contains(&max_windows) {
            return Err(McpError::invalid_params(
                format!("max_windows 必须在 1..={MAX_PREVIEW_WINDOWS} 之间"),
                None,
            ));
        }

        let this = self.clone();
        tokio::task::spawn_blocking(move || -> Result<CallToolResult, McpError> {
            let index_dir = match this.resolve_index_dir() {
                Ok(dir) => dir,
                Err(tool_error) => return Ok(tool_error),
            };
            let searcher = match this.acquire_searcher(&index_dir) {
                Ok(s) => s,
                Err(tool_error) => return Ok(tool_error),
            };
            let registered = dowse::registered_roots(&index_dir).unwrap_or_default();
            match check_mcp_doc_path(&path, &registered) {
                McpDocPathVerdict::Allowed => {}
                McpDocPathVerdict::SensitiveBlocked => {
                    return Ok(sensitive_path_blocked_result(&path));
                }
                McpDocPathVerdict::OutsideRegisteredRoots => {
                    return Ok(path_not_found_result(&path));
                }
            }
            let detail = searcher
                .preview_windows(&path, &query, max_windows)
                .map_err(|e| McpError::invalid_params(format!("查询语法有问题：{e}"), None))?;

            match detail {
                Some(detail) => json_tool_result(to_preview_output(detail)),
                // 路径本身没问题（不是参数错误），是索引里当下就是找不到这篇——
                // 文件可能已被删除、或改名后索引还没重新收录。跟"索引不可用"一样，
                // 是运行时状态问题，agent 应该看得到，所以也是工具级错误。
                None => Ok(path_not_found_result(&path)),
            }
        })
        .await
        .map_err(|e| McpError::internal_error(format!("检索任务执行异常：{e}"), None))?
    }

    #[tool(
        description = "按 Unicode 字符偏移读取某个文件的已索引正文或完整图片 OCR 文本。path 必须取自 search / multi_search / recent_files 结果；内容来自只读索引快照，不会读取索引外的磁盘路径。对于长 PDF / Office 文档 / 大源码文件，请先调 `preview` 获取目标窗口的 `char_offset`，直接传入 `offset_chars` 一步跳到命中段落（无需从 0 顺序翻页）；默认单次返回最多 4000 字，上限 8000，若 `next_offset_chars` 非空可继续向后读。",
        output_schema = schema_for_output::<ReadFileChunkOutput>(),
        annotations(title = "分块读取已索引正文", read_only_hint = true)
    )]
    async fn read_file_chunk(
        &self,
        Parameters(ReadFileChunkParams {
            path,
            offset_chars,
            max_chars,
        }): Parameters<ReadFileChunkParams>,
    ) -> Result<CallToolResult, McpError> {
        if path.trim().is_empty() {
            return Err(McpError::invalid_params("path 不能为空", None));
        }
        if dowse::is_sensitive_path(std::path::Path::new(path.trim())) {
            return Ok(sensitive_path_blocked_result(&path));
        }
        let max_chars = max_chars.unwrap_or(DEFAULT_READ_CHARS);
        if !(1..=MAX_READ_CHARS).contains(&max_chars) {
            return Err(McpError::invalid_params(
                format!("max_chars 必须在 1..={MAX_READ_CHARS} 之间"),
                None,
            ));
        }

        let this = self.clone();
        tokio::task::spawn_blocking(move || -> Result<CallToolResult, McpError> {
            let index_dir = match this.resolve_index_dir() {
                Ok(dir) => dir,
                Err(tool_error) => return Ok(tool_error),
            };
            let searcher = match this.acquire_searcher(&index_dir) {
                Ok(s) => s,
                Err(tool_error) => return Ok(tool_error),
            };
            let registered = dowse::registered_roots(&index_dir).unwrap_or_default();
            match check_mcp_doc_path(&path, &registered) {
                McpDocPathVerdict::Allowed => {}
                McpDocPathVerdict::SensitiveBlocked => {
                    return Ok(sensitive_path_blocked_result(&path));
                }
                McpDocPathVerdict::OutsideRegisteredRoots => {
                    return Ok(path_not_found_result(&path));
                }
            }
            match searcher
                .read_indexed_content_chunk(&path, offset_chars.unwrap_or(0), max_chars)
                .map_err(|e| McpError::internal_error(format!("读取索引正文失败：{e}"), None))?
            {
                Some(chunk) => json_tool_result(ReadFileChunkOutput {
                    content: chunk.content,
                    offset_chars: chunk.offset_chars,
                    returned_chars: chunk.returned_chars,
                    next_offset_chars: chunk.next_offset_chars,
                }),
                None => Ok(path_not_found_result(&path)),
            }
        })
        .await
        .map_err(|e| McpError::internal_error(format!("检索任务执行异常：{e}"), None))?
    }

    #[tool(
        description = "查看本地索引的概况：文档总数、已注册的索引根目录、索引落盘体积、最近一次更新时间，以及当前生效的索引规则（排除目录/追加文本扩展名/单文件体积上限）。不需要参数。",
        output_schema = schema_for_output::<IndexStatusOutput>(),
        annotations(title = "索引状态", read_only_hint = true)
    )]
    async fn index_status(&self) -> Result<CallToolResult, McpError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || -> Result<CallToolResult, McpError> {
            let index_dir = match this.resolve_index_dir() {
                Ok(dir) => dir,
                Err(tool_error) => return Ok(tool_error),
            };
            let searcher = match this.acquire_searcher(&index_dir) {
                Ok(s) => s,
                Err(tool_error) => return Ok(tool_error),
            };
            let roots = match dowse::registered_roots(&index_dir) {
                Ok(r) => r,
                Err(e) => return Ok(index_unavailable_result(&e)),
            };
            let data_dir = match dowse::active_tantivy_dir(&index_dir) {
                Ok(d) => d,
                Err(e) => return Ok(index_unavailable_result(&e)),
            };
            let mut disk_size_bytes = 0u64;
            let mut last_updated: Option<SystemTime> = None;
            for entry in walkdir::WalkDir::new(&data_dir)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                disk_size_bytes += meta.len();
                if let Ok(modified) = meta.modified() {
                    last_updated = Some(match last_updated {
                        Some(prev) if prev >= modified => prev,
                        _ => modified,
                    });
                }
            }
            let status = IndexStatus {
                num_docs: searcher.num_docs(),
                roots,
                disk_size_bytes,
                last_updated,
                rules: dowse::load_rules(&index_dir),
                root_options: dowse::all_root_options(&index_dir).unwrap_or_default(),
            };
            json_tool_result(to_index_status_output(status))
        })
        .await
        .map_err(|e| McpError::internal_error(format!("检索任务执行异常：{e}"), None))?
    }
}

#[prompt_router]
impl DowseMcpServer {
    #[prompt(
        name = "inspect-latest-screenshot",
        description = "读取用户刚刚保存的最新截图及其离线 OCR 文字，提取报错信息或界面文本，并联动定位相关源码或文档"
    )]
    async fn inspect_latest_screenshot(
        &self,
        Parameters(args): Parameters<InspectLatestScreenshotArgs>,
    ) -> Result<GetPromptResult, McpError> {
        let since = args
            .since
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("1h");
        parse_flexible_time_ms("since", since, false, current_unix_ms())?;
        let clean_prefix = parse_clean_path_prefix(args.path_prefix.as_deref())?;
        let scope_clause = match clean_prefix {
            Some(p) => format!("，并传入 `path_prefix: {p:?}`"),
            None => String::new(),
        };

        let text = format!(
            "请帮我查看并诊断我最近保存的截图（无需猜测文件名或关键词）：\n\
             1. 首先调用 `dowse` 的 `recent_files` 工具，参数传 `since: {since:?}`、`kind: \"image\"`、`include_excerpt: true`、`limit: 5`{scope_clause}；若该时间窗内无图片，自动放宽到 `since: \"24h\"` 重试一次。\n\
             2. 阅读最新截图的 `excerpt`（Windows 本地离线 OCR 文字）；若文本被 360 字截断，对该截图的 `path` 调用 `read_file_chunk` 读取完整 OCR 文本。\n\
             3. 从 OCR 文本中提取关键错误码、异常堆栈、函数名或界面文案，拆成 2~5 组精确关键词调用 `multi_search`（RRF 多路融合）在本地索引中定位关联源码或文档。\n\
             4. 对最相关的候选文件调用 `preview` 获取 `line` / `page` / `char_offset` 锚点，必要时用 `read_file_chunk(offset_chars=...)` 直跳对应上下文，给出具体根因与处理建议（注明截图路径与相关代码行号）。"
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("检视最新截图的离线 OCR 文本并联动定位关联代码或文档"),
        )
    }

    #[prompt(
        name = "weekly-work-digest",
        description = "按时间线汇总近期（默认 7 天）修改过的文档、表格、演示稿、PDF、代码与截图，生成有真实路径引用的工作周报摘要"
    )]
    async fn weekly_work_digest(
        &self,
        Parameters(args): Parameters<WeeklyWorkDigestArgs>,
    ) -> Result<GetPromptResult, McpError> {
        let since = args
            .since
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("7d");
        parse_flexible_time_ms("since", since, false, current_unix_ms())?;
        let clean_prefix = parse_clean_path_prefix(args.path_prefix.as_deref())?;
        let scope_clause = match clean_prefix {
            Some(p) => format!("，并传入 `path_prefix: {p:?}` 限定目录"),
            None => String::new(),
        };

        let text = format!(
            "请基于我本地 `dowse` 索引中的近期文件活动，整理一份简明事实型工作摘要（时间范围：`since = {since:?}`）：\n\
             1. 调用 `recent_files`，参数传 `since: {since:?}`、`include_excerpt: true`、`limit: 50`{scope_clause}。\n\
             2. 若返回中 `offset + hits.len() < total_hits`（且总量在合理范围内），继续用 `offset` 翻页补齐该时间窗口内的重要文档、表格（xlsx）、演示稿（pptx）、PDF、笔记（md/txt）及关键截图。\n\
             3. 对标题或开头摘录（`excerpt`）信息不足的核心文档，按需调用 `read_file_chunk` 补充阅读关键段落，切勿凭文件名臆测内容。\n\
             4. 按项目或主题聚类归纳产出与进展，每条结论都引用真实文件路径与修改时间，不编造未出现在索引中的事项。"
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
                .with_description("基于近期文件时间线与正文摘录生成事实型工作周报"),
        )
    }

    #[prompt(
        name = "deep-doc-research",
        description = "对指定主题展开中英双语/同义词多路 RRF 检索，并用多窗口 preview + char_offset 直跳大文档命中页码/行号完成深度调研"
    )]
    async fn deep_doc_research(
        &self,
        Parameters(args): Parameters<DeepDocResearchArgs>,
    ) -> Result<GetPromptResult, McpError> {
        let topic = args.topic.trim();
        if topic.is_empty() {
            return Err(McpError::invalid_params("topic 不能为空", None));
        }
        let clean_prefix = parse_clean_path_prefix(args.path_prefix.as_deref())?;
        let scope_clause = match clean_prefix {
            Some(p) => format!("（统一附加 `path_prefix: {p:?}`）"),
            None => String::new(),
        };

        let text = format!(
            "请在本地 `dowse` 索引中围绕主题「{topic}」开展深度检索与交叉核实{scope_clause}：\n\
             1. **多路同义词扇出**：将「{topic}」拆解扩展为 4~6 组简短的中英双语术语、近义词、缩写或中文文件名拼音首字母子查询，调用一次 `multi_search`（RRF 融合排序），优先关注同时命中多路查询（`matched_queries` 较多）的顶部候选，并查看 `per_query_totals` 判断哪类表述最有效。\n\
             2. **多窗口精确定位**：对排名前列的候选文件（尤其是长 PDF、Office 文档或大源码文件）调用 `preview`，查看所有命中窗口及其精确的 `page`（PDF 页码）、`line`（代码行号）与 `char_offset`。\n\
             3. **按锚点直跳阅读**：需要深入阅读某处窗口前后更完整的章节时，直接把该窗口的 `char_offset` 传给 `read_file_chunk` 的 `offset_chars` 参数直达目标位置，**严禁对长文档从 `offset_chars = 0` 盲目顺序翻全文浪费上下文**。\n\
             4. **严谨引用作答**：综合多份本地资料回答问题，每处关键事实、数据或配置均注明精确文件路径及对应的 PDF 页码（`page`）或源码行号（`line`）；若某结论仅是推测或本地索引未收录，请明确指出边界。"
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)]).with_description(
                format!("围绕「{topic}」执行多路 RRF 检索与 char_offset 精准直跳调研"),
            ),
        )
    }
}

#[tool_handler]
#[prompt_handler(router = self.prompt_router)]
impl ServerHandler for DowseMcpServer {
    fn get_info(&self) -> InitializeResult {
        InitializeResult::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        )
        .with_server_info(
            Implementation::new("dowse", env!("CARGO_PKG_VERSION"))
                .with_title("dowse — Local File Search")
                .with_description("Windows 本地文件全文搜索的只读 MCP server")
                .with_website_url("https://lter.space/dowse/"),
        )
        .with_instructions(
            "dowse 是本地 Tantivy BM25 词法全文 + Windows 离线截图/PDF/Office OCR 索引的只读 MCP 接口（非向量 embedding 数据库）。\
             核心工具与高效工作流：\
             1) `multi_search`（首选探索检索）：一次传入 2..=10 组中英双语、同义词、缩写或文件名拼音首字母子查询（如 `[\"报销 差旅\", \"reimbursement\", \"住宿标准\", \"bxgf\"]`），用 RRF 融合排序把多路共指文档推到榜首；勿把冗长自然语言整句塞进单条查询。\
             2) `search`（单路精确语法与排序翻页）：支持空格/逗号 AND、大写 `OR`、`NOT`/`-词`、`text:`（仅正文/OCR）、`path:`、`mtime:>YYYY-MM-DD`、`size:<10mb`，以及 `sort`（`relevance`/`mtime`/`size`）与 `limit`/`offset`。\
             3) `recent_files`（零关键词时间线 & 最新截图）：无需猜关键词即可按 `since`（如 `\"15m\"`/`\"2h\"`/`\"7d\"`/`\"YYYY-MM-DD\"`）和 `kind`（`\"image\"` 看刚截的图及离线 OCR 文字，`\"text\"` 看近期改过的文档/表格/PDF/代码）倒序浏览。\
             4) `preview` + `read_file_chunk`（按锚点直跳阅读，节省 90% 上下文）：`preview` 返回同文件多处命中窗口及精确 `page`（PDF 页码）、`line`（行号）和 `char_offset`；读长文档指定章节时直接把 `char_offset` 传给 `read_file_chunk(offset_chars=...)` 直达目标段落，不必从 0 盲翻全文。\
             5) 收窄目录统一传 `path_prefix`（精确目录边界，防同名兄弟目录串味），按后缀传 `ext`；若搜不到可调 `index_status` 核对已收录根目录与排除规则。本服务完全只读。",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_highlights_wraps_ranges_with_marks() {
        #[allow(clippy::single_range_in_vec_init)]
        let ranges = [0..5];
        let out = mark_highlights("hello world", &ranges);
        assert_eq!(out, "«hello» world");
    }

    #[test]
    fn mark_highlights_multiple_ranges() {
        let out = mark_highlights("限流中间件的实现", &[0..6, 12..15]);
        assert_eq!(out, "«限流»中间«件»的实现");
    }

    #[test]
    fn mark_highlights_no_ranges_returns_original() {
        let out = mark_highlights("nothing highlighted", &[]);
        assert_eq!(out, "nothing highlighted");
    }

    #[test]
    fn parse_flexible_time_supports_relative_calendar_rfc3339_and_unix_ms() {
        let fixed_now: i64 = 1_760_000_000_000;

        assert_eq!(
            parse_flexible_time_ms("since", "30s", false, fixed_now).unwrap(),
            fixed_now - 30 * MS_PER_SEC
        );
        assert_eq!(
            parse_flexible_time_ms("since", "15m", false, fixed_now).unwrap(),
            fixed_now - 15 * MS_PER_MIN
        );
        assert_eq!(
            parse_flexible_time_ms("since", "2H", false, fixed_now).unwrap(),
            fixed_now - 2 * MS_PER_HOUR
        );
        assert_eq!(
            parse_flexible_time_ms("since", "7d", false, fixed_now).unwrap(),
            fixed_now - 7 * MS_PER_DAY
        );
        assert_eq!(
            parse_flexible_time_ms("since", "2w", false, fixed_now).unwrap(),
            fixed_now - 14 * MS_PER_DAY
        );

        // YYYY-MM-DD：since 取当天 00:00:00.000Z，until 取当天 23:59:59.999Z
        let day_start = civil_date_to_utc_ms(2026, 3, 15);
        assert_eq!(
            parse_flexible_time_ms("since", "2026-03-15", false, fixed_now).unwrap(),
            day_start
        );
        assert_eq!(
            parse_flexible_time_ms("until", "2026-03-15", true, fixed_now).unwrap(),
            day_start + MS_PER_DAY - 1
        );

        // YYYY-MM：until 覆盖整月直至月末最后一毫秒
        let mar_start = civil_date_to_utc_ms(2026, 3, 1);
        let apr_start = civil_date_to_utc_ms(2026, 4, 1);
        assert_eq!(
            parse_flexible_time_ms("since", "2026-03", false, fixed_now).unwrap(),
            mar_start
        );
        assert_eq!(
            parse_flexible_time_ms("until", "2026-03", true, fixed_now).unwrap(),
            apr_start - 1
        );

        // RFC3339（Z 与 +08:00 等价同一绝对时刻）
        let utc_ts =
            parse_flexible_time_ms("since", "2026-03-15T02:30:45.250Z", false, fixed_now).unwrap();
        let cst_ts =
            parse_flexible_time_ms("since", "2026-03-15T10:30:45.25+08:00", false, fixed_now)
                .unwrap();
        assert_eq!(utc_ts, cst_ts);
        assert_eq!(
            utc_ts,
            day_start + 2 * MS_PER_HOUR + 30 * MS_PER_MIN + 45 * MS_PER_SEC + 250
        );

        // 原始 Unix 毫秒整数
        assert_eq!(
            parse_flexible_time_ms("since", "1700000000123", false, fixed_now).unwrap(),
            1_700_000_000_123
        );

        // 非法字符串一律返回 invalid_params
        for bad in [
            "",
            "   ",
            "0m",
            "-5h",
            "10y",
            "2026-13-01",
            "2026-02-29",
            "2026-03-15T10:00:00",
            "2026-03-15T10:00:00+8时",
            "2026-03-15T10:00:00+😀",
            "yesterday",
        ] {
            assert!(
                parse_flexible_time_ms("since", bad, false, fixed_now).is_err(),
                "应当拒绝非法时间输入: {bad:?}"
            );
        }
        assert!(matches!(
            parse_rfc3339_ms("2026-03-15T10:00:00+8时"),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_rfc3339_ms("2026-03-15T10:00:00+😀"),
            Some(Err(_))
        ));
    }

    #[tokio::test]
    async fn search_rejects_empty_query() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .search(Parameters(SearchParams {
                query: "   ".to_owned(),
                ..Default::default()
            }))
            .await
            .expect_err("空查询词应该报参数错误");
        assert!(err.message.contains("query"));
    }

    #[tokio::test]
    async fn search_rejects_unsafe_pagination() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                limit: Some(0),
                ..Default::default()
            }))
            .await
            .expect_err("limit=0 应该报参数错误");
        assert!(err.message.contains("limit"));

        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                limit: Some(MAX_SEARCH_LIMIT + 1),
                ..Default::default()
            }))
            .await
            .expect_err("过大的 limit 应该报参数错误");
        assert!(err.message.contains(&MAX_SEARCH_LIMIT.to_string()));

        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                offset: Some(MAX_SEARCH_OFFSET + 1),
                ..Default::default()
            }))
            .await
            .expect_err("过大的 offset 应该报参数错误");
        assert!(err.message.contains(&MAX_SEARCH_OFFSET.to_string()));
    }

    #[tokio::test]
    async fn search_rejects_empty_ext_string() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                ext: Some(String::new()),
                ..Default::default()
            }))
            .await
            .expect_err("空字符串的 ext 应该报参数错误");
        assert!(err.message.contains("ext"));
    }

    #[tokio::test]
    async fn search_on_missing_index_returns_tool_level_error_with_build_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_index = tmp.path().join("no-such-index");
        let server = DowseMcpServer::new(missing_index);

        let result = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                ..Default::default()
            }))
            .await
            .expect("索引不存在不应该让 tools/call 本身失败，而是回一个 isError:true 的结果");
        assert_eq!(result.is_error, Some(true));
        let structured = result.structured_content.expect("应该带结构化错误内容");
        let message = structured["message"].as_str().unwrap_or_default();
        let hint = structured["hint"].as_str().unwrap_or_default();
        assert!(
            hint.contains("dowse index"),
            "hint 字段应带建库指引: {structured:#?}"
        );
        assert!(!message.is_empty());
    }

    #[tokio::test]
    async fn preview_rejects_empty_path_and_invalid_max_windows() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .preview(Parameters(PreviewParams {
                path: "".to_owned(),
                query: "笔记".to_owned(),
                max_windows: None,
            }))
            .await
            .expect_err("空 path 应该报参数错误");
        assert!(err.message.contains("path"));

        let err = server
            .preview(Parameters(PreviewParams {
                path: r"C:\note.md".to_owned(),
                query: "笔记".to_owned(),
                max_windows: Some(MAX_PREVIEW_WINDOWS + 1),
            }))
            .await
            .expect_err("max_windows 越界应该报参数错误");
        assert!(err.message.contains("max_windows"));
    }

    #[tokio::test]
    async fn preview_on_missing_index_returns_tool_level_error_with_build_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_index = tmp.path().join("no-such-index");
        let server = DowseMcpServer::new(missing_index);

        let result = server
            .preview(Parameters(PreviewParams {
                path: "C:\\somewhere\\note.md".to_owned(),
                query: "笔记".to_owned(),
                max_windows: None,
            }))
            .await
            .expect("索引不存在不应该让 tools/call 本身失败，而是回一个 isError:true 的结果");
        assert_eq!(result.is_error, Some(true));
        let structured = result.structured_content.expect("应该带结构化错误内容");
        let hint = structured["hint"].as_str().unwrap_or_default();
        assert!(
            hint.contains("dowse index"),
            "hint 字段应带建库指引: {structured:#?}"
        );
    }

    #[tokio::test]
    async fn index_status_on_missing_index_returns_tool_level_error_with_build_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_index = tmp.path().join("no-such-index");
        let server = DowseMcpServer::new(missing_index);

        let result = server
            .index_status()
            .await
            .expect("索引不存在不应该让 tools/call 本身失败，而是回一个 isError:true 的结果");
        assert_eq!(result.is_error, Some(true));
        let structured = result.structured_content.expect("应该带结构化错误内容");
        let hint = structured["hint"].as_str().unwrap_or_default();
        assert!(
            hint.contains("dowse index"),
            "hint 字段应带建库指引: {structured:#?}"
        );
    }

    #[tokio::test]
    async fn search_and_preview_round_trip_on_real_index() {
        crate::enable_fast_test_walkdir();
        let index_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-mcp-test-")
            .tempdir()
            .unwrap();
        let doc_text = "系统采用分布式限流器保护后端服务。";
        std::fs::write(target_dir.path().join("note.md"), doc_text).unwrap();
        dowse::rebuild_index(index_dir.path(), target_dir.path()).unwrap();

        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        let search_result = server
            .search(Parameters(SearchParams {
                query: "限流器".to_owned(),
                ..Default::default()
            }))
            .await
            .expect("索引存在，search 不应该报错");
        assert_ne!(search_result.is_error, Some(true));
        let search_out: SearchOutput = search_result
            .into_typed()
            .expect("search 的 structured_content 应该能解回 SearchOutput");
        assert_eq!(search_out.hits.len(), 1);
        assert!(search_out.hits[0].snippet.contains(HL_OPEN));
        assert_eq!(search_out.hits[0].kind, "md");
        assert!(search_out.hits[0].score.is_some());
        assert_eq!(search_out.total_hits, 1);
        assert_eq!(search_out.total_docs, 1);

        let path = search_out.hits[0].path.clone();
        let preview_result = server
            .preview(Parameters(PreviewParams {
                path: path.clone(),
                query: "限流器".to_owned(),
                max_windows: None,
            }))
            .await
            .expect("文件存在，preview 不应该报错");
        assert_ne!(preview_result.is_error, Some(true));
        let preview_out: PreviewOutput = preview_result
            .into_typed()
            .expect("preview 的 structured_content 应该能解回 PreviewOutput");
        assert!(preview_out.snippet.contains(HL_OPEN));
        assert_eq!(preview_out.kind, "md");
        assert!(preview_out.size > 0);
        assert_eq!(preview_out.match_count, 1);
        assert_eq!(preview_out.total_chars, doc_text.chars().count());
        assert_eq!(preview_out.windows.len(), 1);
        assert_eq!(preview_out.windows[0].char_offset, 0);
        assert_eq!(preview_out.windows[0].line, Some(1));

        let first_chunk: ReadFileChunkOutput = server
            .read_file_chunk(Parameters(ReadFileChunkParams {
                path: path.clone(),
                offset_chars: None,
                max_chars: Some(5),
            }))
            .await
            .expect("已索引文件应该能分块读取")
            .into_typed()
            .expect("read_file_chunk 应返回结构化内容");
        assert_eq!(first_chunk.content, "系统采用分");
        assert_eq!(first_chunk.returned_chars, 5);
        assert!(first_chunk.next_offset_chars.is_some());

        let tail: ReadFileChunkOutput = server
            .read_file_chunk(Parameters(ReadFileChunkParams {
                path,
                offset_chars: first_chunk.next_offset_chars,
                max_chars: Some(MAX_READ_CHARS),
            }))
            .await
            .expect("下一页应该能继续读取")
            .into_typed()
            .expect("下一页应返回结构化内容");
        assert!(tail.content.contains("限流器"));
        assert_eq!(tail.next_offset_chars, None);

        let status_result = server
            .index_status()
            .await
            .expect("索引存在，index_status 不应该报错");
        assert_ne!(status_result.is_error, Some(true));
        let status_out: IndexStatusOutput = status_result
            .into_typed()
            .expect("index_status 的 structured_content 应该能解回 IndexStatusOutput");
        assert_eq!(status_out.num_docs, 1);
        assert_eq!(status_out.roots.len(), 1);
        assert!(status_out.disk_size_bytes > 0);
        assert!(status_out.last_updated_unix_ms.is_some());
        assert_eq!(status_out.rules.max_file_mb, 20);
        assert_eq!(status_out.rules.max_text_file_mb, None);
        assert_eq!(status_out.rules.head_only_text_kb, 32);
        assert!(status_out.rules.exclude_exts.is_empty());
        assert!(status_out.rules.ignore_patterns.is_empty());
        assert!(status_out.rules.skip_cloud_placeholders);
        assert!(status_out.rules.respect_gitignore);
        assert!(!status_out.rules.exclude_dirs.is_empty());
    }

    #[tokio::test]
    async fn multi_search_and_recent_files_and_prompts_work_end_to_end() {
        crate::enable_fast_test_walkdir();
        let index_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-mcp-w2-")
            .tempdir()
            .unwrap();

        let older = target_dir.path().join("draft_cn.md");
        let newer = target_dir.path().join("travel_policy.md");
        std::fs::write(&older, "报销 报销 报销 临时记录。").unwrap();
        std::fs::write(
            &newer,
            "2026 差旅报销总则（Travel Reimbursement Standard）：住宿上限 650 元。",
        )
        .unwrap();
        // 显式拉开两个文件的 mtime，确保 recent_files 顺序 100% 确定
        let now = SystemTime::now();
        std::fs::File::options()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(now - std::time::Duration::from_secs(3600))
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&newer)
            .unwrap()
            .set_modified(now)
            .unwrap();

        dowse::rebuild_index(index_dir.path(), target_dir.path()).unwrap();
        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        // 1) multi_search：双语同义词 RRF 融合将 travel_policy.md 推上第 1
        let rrf_out: MultiSearchOutput = server
            .multi_search(Parameters(MultiSearchParams {
                queries: vec!["报销".to_owned(), "reimbursement".to_owned()],
                limit: Some(10),
                ext: Some("md".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(rrf_out.unique_candidates, 2);
        assert_eq!(rrf_out.total_docs, 2);
        assert!(rrf_out.hits[0].path.ends_with("travel_policy.md"));
        assert_eq!(
            rrf_out.hits[0].matched_queries,
            vec!["报销", "reimbursement"]
        );
        assert!(rrf_out.hits[0].snippet.contains(HL_OPEN));

        // 2) recent_files：无需查询词按 mtime 降序返回并附带开头摘录
        let recent_out: RecentFilesOutput = server
            .recent_files(Parameters(RecentFilesParams {
                since: Some("2h".to_owned()),
                until: None,
                ext: Some("md".to_owned()),
                kind: Some("text".to_owned()),
                path_prefix: None,
                limit: Some(10),
                offset: None,
                include_excerpt: Some(true),
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(recent_out.total_hits, 2);
        assert!(recent_out.hits[0].path.ends_with("travel_policy.md"));
        assert!(recent_out.hits[1].path.ends_with("draft_cn.md"));
        assert!(
            recent_out.hits[0]
                .excerpt
                .as_deref()
                .unwrap_or_default()
                .contains("Travel Reimbursement")
        );

        // 3) prompt_router 暴露全部 3 个内置工作流 Prompt
        let prompt_names: Vec<String> = server
            .prompt_router
            .list_all()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(
            prompt_names,
            vec![
                "deep-doc-research",
                "inspect-latest-screenshot",
                "weekly-work-digest"
            ]
        );
    }

    #[tokio::test]
    async fn read_file_chunk_rejects_oversized_page() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .read_file_chunk(Parameters(ReadFileChunkParams {
                path: "C:\\somewhere\\note.md".to_owned(),
                offset_chars: None,
                max_chars: Some(MAX_READ_CHARS + 1),
            }))
            .await
            .expect_err("超过单页上限应该报参数错误");
        assert!(err.message.contains(&MAX_READ_CHARS.to_string()));
    }

    #[test]
    fn parse_sort_maps_known_values_and_rejects_unknown() {
        assert_eq!(parse_sort(None).unwrap(), SortMode::Relevance);
        assert_eq!(parse_sort(Some("relevance")).unwrap(), SortMode::Relevance);
        assert_eq!(parse_sort(Some("mtime")).unwrap(), SortMode::MtimeDesc);
        assert_eq!(parse_sort(Some("size")).unwrap(), SortMode::SizeDesc);
        assert!(parse_sort(Some("bogus")).is_err());
        assert!(parse_sort(Some("mtime_desc")).is_err());
    }

    #[test]
    fn clean_ext_tokens_drops_empty_segments() {
        assert_eq!(
            crate::clean_ext_tokens("md,,txt".split(',')),
            vec!["md", "txt"]
        );
        assert_eq!(crate::clean_ext_tokens("md".split(',')), vec!["md"]);
        assert!(crate::clean_ext_tokens("".split(',')).is_empty());
        assert!(crate::clean_ext_tokens(",,".split(',')).is_empty());
        assert_eq!(
            crate::clean_ext_tokens("md, PDF".split(',')),
            vec!["md", "pdf"]
        );
        assert_eq!(
            crate::clean_ext_tokens(".rs, .MD, ..pdf".split(',')),
            vec!["rs", "md", "pdf"]
        );
        assert!(crate::clean_ext_tokens(".".split(',')).is_empty());
        assert!(crate::clean_ext_tokens("., ..".split(',')).is_empty());
        assert!(parse_ext_tokens_named(Some("."), "exclude_ext").is_err());
        assert!(parse_ext_tokens_named(Some(".."), "exclude_ext").is_err());
        assert!(crate::clean_ext_tokens(" , ".split(',')).is_empty());
    }

    #[tokio::test]
    async fn search_rejects_unknown_sort() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                sort: Some("bogus".to_owned()),
                ..Default::default()
            }))
            .await
            .expect_err("未知 sort 应该报参数错误");
        assert!(err.message.contains("sort"));
    }

    #[tokio::test]
    async fn search_supports_sort_multi_ext_and_offset() {
        crate::enable_fast_test_walkdir();
        let index_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-mcp-adv-")
            .tempdir()
            .unwrap();
        std::fs::write(target_dir.path().join("a.md"), "限流 限流 限流 aaaaaaaaaa").unwrap();
        std::fs::write(target_dir.path().join("b.md"), "限流 bb").unwrap();
        std::fs::write(target_dir.path().join("c.txt"), "限流 ccccc").unwrap();
        dowse::rebuild_index(index_dir.path(), target_dir.path()).unwrap();
        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        let all: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                ext: Some("md,txt".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(all.total_hits, 3);
        assert_eq!(all.hits.len(), 3);
        assert!(all.hits.iter().all(|h| h.score.is_some()));

        let md: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                ext: Some("md".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(md.total_hits, 2);
        assert!(md.hits.iter().all(|h| h.kind == "md"));

        let by_size: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                sort: Some("size".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert!(
            by_size.hits.iter().all(|h| h.score.is_none()),
            "size 排序不应带 score"
        );

        let page1: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: Some(1),
                offset: Some(0),
                sort: Some("size".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(page1.total_hits, 3);
        assert_eq!(page1.hits.len(), 1);
        let page2: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: Some(1),
                offset: Some(1),
                sort: Some("size".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(page2.hits.len(), 1);
        assert_ne!(page1.hits[0].path, page2.hits[0].path, "翻页应拿到不同文档");
    }

    #[tokio::test]
    async fn from_data_dir_follows_live_storage_dir_migration() {
        crate::enable_fast_test_walkdir();
        let data_dir = tempfile::tempdir().unwrap();
        let custom_storage = tempfile::tempdir().unwrap();
        let docs_a = tempfile::Builder::new()
            .prefix("dowse-mcp-a-")
            .tempdir()
            .unwrap();
        let docs_b = tempfile::Builder::new()
            .prefix("dowse-mcp-b-")
            .tempdir()
            .unwrap();
        std::fs::write(docs_a.path().join("a.md"), "default_storage_marker_one").unwrap();
        std::fs::write(docs_b.path().join("b.md"), "custom_storage_marker_two").unwrap();

        dowse::rebuild_index(&data_dir.path().join("index"), docs_a.path()).unwrap();
        dowse::rebuild_index(&custom_storage.path().join("index"), docs_b.path()).unwrap();

        let server = DowseMcpServer::from_data_dir(data_dir.path().to_path_buf());
        let first: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "default_storage_marker_one".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(first.total_hits, 1);

        let cfg = serde_json::json!({
            "storage_dir": custom_storage.path().to_string_lossy(),
        });
        std::fs::write(
            data_dir.path().join("config.json"),
            serde_json::to_vec(&cfg).unwrap(),
        )
        .unwrap();

        let second: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "custom_storage_marker_two".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(second.total_hits, 1);
    }

    #[tokio::test]
    async fn search_rejects_empty_path_prefix_and_scopes_directory_with_accurate_pagination() {
        crate::enable_fast_test_walkdir();
        let index_dir = tempfile::tempdir().unwrap();
        let root = tempfile::Builder::new()
            .prefix("dowse-mcp-pfx-")
            .tempdir()
            .unwrap();
        let docs = root.path().join("docs");
        let docs_sub = docs.join("sub");
        let docs_cn = root.path().join("docs中文");
        let docs_2 = root.path().join("docs2");
        for d in [&docs_sub, &docs_cn, &docs_2] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(docs.join("a.md"), "限流 aaaaa").unwrap();
        std::fs::write(docs_sub.join("b.md"), "限流 bb").unwrap();
        std::fs::write(docs_cn.join("leak_cn.md"), "限流 ccccccccc").unwrap();
        std::fs::write(docs_2.join("leak_2.md"), "限流 ddddddddd").unwrap();
        dowse::rebuild_index(index_dir.path(), root.path()).unwrap();

        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        let err = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                path_prefix: Some("   ".to_owned()),
                ..Default::default()
            }))
            .await
            .expect_err("空白 path_prefix 应报参数错误");
        assert!(err.message.contains("path_prefix"));

        let slash_prefix = docs.to_string_lossy().replace('\\', "/");
        let page1: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: Some(1),
                offset: Some(0),
                path_prefix: Some(slash_prefix.clone()),
                sort: Some("size".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(page1.total_hits, 2);
        assert_eq!(page1.total_docs, 4);
        assert_eq!(page1.hits.len(), 1);
        assert!(page1.hits[0].path.ends_with("a.md"));

        let page2: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: Some(1),
                offset: Some(1),
                path_prefix: Some(slash_prefix),
                sort: Some("size".to_owned()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(page2.total_hits, 2);
        assert_eq!(page2.hits.len(), 1);
        assert!(page2.hits[0].path.ends_with("b.md"));
    }

    #[tokio::test]
    async fn search_and_multi_search_support_exclude_filters_and_first_line() {
        crate::enable_fast_test_walkdir();
        let index_dir = tempfile::tempdir().unwrap();
        let root = tempfile::Builder::new()
            .prefix("dowse-mcp-excl-")
            .tempdir()
            .unwrap();
        let src = root.path().join("src");
        let gen_dir = root.path().join("gen");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&gen_dir).unwrap();

        std::fs::write(src.join("handler.rs"), "line1\nfn projection_outbox() {}\n").unwrap();
        std::fs::write(src.join("dump.csv"), "id\nprojection_outbox\n").unwrap();
        std::fs::write(gen_dir.join("stub.rs"), "fn projection_outbox() {}").unwrap();

        dowse::rebuild_index(index_dir.path(), root.path()).unwrap();
        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        let gen_str = gen_dir.to_string_lossy().replace('\\', "/");
        let res: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "projection_outbox".to_owned(),
                exclude_ext: Some("csv".to_owned()),
                exclude_path: Some(vec![gen_str.clone()]),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(res.total_hits, 1);
        assert!(res.hits[0].path.ends_with("handler.rs"));
        assert_eq!(res.hits[0].first_line, Some(2));

        let multi: MultiSearchOutput = server
            .multi_search(Parameters(MultiSearchParams {
                queries: vec!["projection_outbox".to_owned(), "handler".to_owned()],
                exclude_ext: Some("csv".to_owned()),
                exclude_path: Some(vec![gen_str]),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(multi.hits.len(), 1);
        assert!(multi.hits[0].path.ends_with("handler.rs"));
        assert_eq!(multi.hits[0].first_line, Some(2));
    }

    #[test]
    fn params_deserialize_ext_and_exclude_ext_as_csv_or_array() {
        let csv_search: SearchParams = serde_json::from_value(json!({
            "query": "hello",
            "ext": "md,pdf",
            "exclude_ext": "log,json"
        }))
        .unwrap();
        assert_eq!(csv_search.ext.as_deref(), Some("md,pdf"));
        assert_eq!(csv_search.exclude_ext.as_deref(), Some("log,json"));

        let seq_search: SearchParams = serde_json::from_value(json!({
            "query": "hello",
            "ext": ["md", "pdf"],
            "exclude_ext": ["log", "json"]
        }))
        .unwrap();
        assert_eq!(seq_search.ext.as_deref(), Some("md,pdf"));
        assert_eq!(seq_search.exclude_ext.as_deref(), Some("log,json"));

        let seq_multi: MultiSearchParams = serde_json::from_value(json!({
            "queries": ["hello"],
            "ext": ["go", "rs"],
            "exclude_ext": ["csv"]
        }))
        .unwrap();
        assert_eq!(seq_multi.ext.as_deref(), Some("go,rs"));
        assert_eq!(seq_multi.exclude_ext.as_deref(), Some("csv"));

        // 空数组与空串保持一致：反序列化为 Some("") 并由 parse_ext_tokens 拒绝
        let empty_seq: SearchParams = serde_json::from_value(json!({
            "query": "hello",
            "ext": []
        }))
        .unwrap();
        assert_eq!(empty_seq.ext.as_deref(), Some(""));
        assert!(parse_ext_tokens(empty_seq.ext.as_deref()).is_err());
    }

    #[tokio::test]
    async fn mcp_searcher_cache_reloads_incremental_and_switches_generation() {
        crate::enable_fast_test_walkdir();
        let index_dir = tempfile::tempdir().unwrap();
        let root = tempfile::Builder::new()
            .prefix("dowse-mcp-cache-")
            .tempdir()
            .unwrap();
        std::fs::write(root.path().join("alpha.md"), "alpha_marker_001").unwrap();
        dowse::rebuild_index(index_dir.path(), root.path()).unwrap();

        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        // 1) 并发查询复用同一份 Arc<Searcher>
        let (r1, r2) = tokio::join!(
            server.search(Parameters(SearchParams {
                query: "alpha_marker_001".to_owned(),
                ..Default::default()
            })),
            server.search(Parameters(SearchParams {
                query: "alpha_marker_001".to_owned(),
                ..Default::default()
            })),
        );
        let o1: SearchOutput = r1.unwrap().into_typed().unwrap();
        let o2: SearchOutput = r2.unwrap().into_typed().unwrap();
        assert_eq!(o1.total_hits, 1);
        assert_eq!(o2.total_hits, 1);

        let ptr_before = {
            let guard = server.searcher_cache.lock().unwrap();
            Arc::as_ptr(&guard.as_ref().unwrap().searcher) as usize
        };

        // 2) 同代际增量提交：缓存命中 + reload() 立即看到新文档，指针不变
        let beta_path = root.path().join("beta.md");
        std::fs::write(&beta_path, "beta_incremental_002").unwrap();
        {
            let mut updater = dowse::IndexUpdater::open(index_dir.path()).unwrap();
            let canonical_beta = beta_path.canonicalize().unwrap();
            updater
                .apply(&[dowse::PendingChange {
                    path: canonical_beta,
                    op: dowse::PendingOp::Upsert,
                }])
                .unwrap();
        }
        let o_inc: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "beta_incremental_002".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(o_inc.total_hits, 1);

        // 弱引用占住旧实例的内存地址：旧实例先释放、后打开新实例，否则新实例可能分到同一地址
        let (ptr_after_inc, _keep_address) = {
            let guard = server.searcher_cache.lock().unwrap();
            let searcher = &guard.as_ref().unwrap().searcher;
            (Arc::as_ptr(searcher) as usize, Arc::downgrade(searcher))
        };
        assert_eq!(
            ptr_before, ptr_after_inc,
            "同代际增量提交应复用已缓存 Searcher"
        );

        // 3) 全量代际重建：active_tantivy_dir 变化后自动切换新代际并读到新文档
        std::fs::write(root.path().join("gamma.md"), "gamma_rebuild_003").unwrap();
        dowse::rebuild_index(index_dir.path(), root.path()).unwrap();

        let o_gen: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "gamma_rebuild_003".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(o_gen.total_hits, 1);

        let ptr_after_gen = {
            let guard = server.searcher_cache.lock().unwrap();
            Arc::as_ptr(&guard.as_ref().unwrap().searcher) as usize
        };
        assert_ne!(
            ptr_after_inc, ptr_after_gen,
            "全量代际切换后应替换缓存 Searcher 以释放旧代际句柄"
        );

        // 4) index_status 复用已缓存的 Arc<Searcher>，不重新打开独立句柄
        let st: IndexStatusOutput = server.index_status().await.unwrap().into_typed().unwrap();
        assert_eq!(st.num_docs, 3);
        let ptr_after_status = {
            let guard = server.searcher_cache.lock().unwrap();
            Arc::as_ptr(&guard.as_ref().unwrap().searcher) as usize
        };
        assert_eq!(
            ptr_after_gen, ptr_after_status,
            "index_status 应直接复用缓存中的 Searcher 实例"
        );

        // 5) 空闲 TTL 淘汰：有在途克隆引用时不卸载，引用归还且超时后自动置 None 释放 mmap 句柄
        let inflight_clone = {
            let mut guard = server.searcher_cache.lock().unwrap();
            let entry = guard.as_mut().unwrap();
            entry.last_used = Instant::now() - SEARCHER_IDLE_TTL - Duration::from_secs(1);
            Arc::clone(&entry.searcher)
        };
        assert!(
            !DowseMcpServer::evict_if_idle(&server.searcher_cache, SEARCHER_IDLE_TTL),
            "仍有在途查询持有 Arc<Searcher> 时不应卸载缓存"
        );
        drop(inflight_clone);
        assert!(
            DowseMcpServer::evict_if_idle(&server.searcher_cache, SEARCHER_IDLE_TTL),
            "空闲超过 45s 且 strong_count==1 时应立即卸载缓存释放 mmap"
        );
        assert!(server.searcher_cache.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn mcp_rejects_oversized_queries_and_enforces_output_char_budgets() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let too_long = "a".repeat(MAX_QUERY_BYTES + 1);

        let err_s = server
            .search(Parameters(SearchParams {
                query: too_long.clone(),
                ..Default::default()
            }))
            .await
            .expect_err("超 4096 字节 query 必须返回 invalid_params");
        assert!(err_s.message.contains("4096"));

        let err_m = server
            .multi_search(Parameters(MultiSearchParams {
                queries: vec!["ok".to_owned(), too_long.clone()],
                ..Default::default()
            }))
            .await
            .expect_err("超 4096 字节 queries[1] 必须返回 invalid_params");
        assert!(err_m.message.contains("queries[1]"));

        let err_p = server
            .preview(Parameters(PreviewParams {
                path: r"C:\demo\a.md".to_owned(),
                query: too_long,
                max_windows: None,
            }))
            .await
            .expect_err("preview 超 4096 字节 query 必须返回 invalid_params");
        assert!(err_p.message.contains("4096"));

        // 验证多窗口 preview 与多命中 search 的输出字符预算收敛（包含多字节中文与 «» 高亮）
        let huge_window = "中文高亮«关键词»测试片段".repeat(250); // ~3250 chars
        let detail = PreviewDetail {
            size: 100,
            mtime: 1,
            ext: "md".to_owned(),
            match_count: 20,
            total_chars: 80_000,
            windows: (0..20)
                .map(|i| dowse::PreviewWindow {
                    snippet: huge_window.clone(),
                    highlighted: Vec::new(),
                    char_offset: i * 4_000,
                    line: Some(i + 1),
                    page: None,
                })
                .collect(),
        };
        let preview_out = to_preview_output(detail);
        assert!(preview_out.windows.len() < 20, "超出预算的多余窗口应被截断");
        let total_win_chars: usize = preview_out
            .windows
            .iter()
            .map(|w| w.snippet.chars().count())
            .sum();
        assert!(total_win_chars <= MAX_PREVIEW_TOTAL_CHARS);

        let mut search_hits: Vec<SearchHitOut> = (0..50)
            .map(|i| SearchHitOut {
                path: format!(r"C:\repo\doc_{i}.md"),
                score: Some(1.0),
                snippet: "前缀说明«命中词条»尾部补充".repeat(120),
                kind: "md".to_owned(),
                first_line: Some(1),
                first_page: None,
            })
            .collect();
        enforce_search_hits_budget(&mut search_hits, MAX_TOOL_TEXT_BUDGET_CHARS);
        let total_search_chars: usize = search_hits
            .iter()
            .map(|h| h.path.chars().count() + h.snippet.chars().count())
            .sum();
        assert!(total_search_chars <= MAX_TOOL_TEXT_BUDGET_CHARS);
    }

    #[tokio::test]
    async fn mcp_filters_unregistered_orphan_root_docs_and_adjusts_total_hits() {
        crate::enable_fast_test_walkdir();
        let storage = tempfile::tempdir().unwrap();
        let index_dir = storage.path().join("index");
        let root_a = tempfile::Builder::new()
            .prefix("dowse-mcp-ra-")
            .tempdir()
            .unwrap();
        let root_b = tempfile::Builder::new()
            .prefix("dowse-mcp-rb-")
            .tempdir()
            .unwrap();
        let doc_a = root_a.path().join("keep.md");
        let doc_b = root_b.path().join("orphan.md");
        std::fs::write(&doc_a, "shared_orphan_probe_token alpha").unwrap();
        std::fs::write(&doc_b, "shared_orphan_probe_token beta").unwrap();

        dowse::rebuild_index(&index_dir, root_a.path()).unwrap();
        {
            let mut updater = dowse::IndexUpdater::open(&index_dir).unwrap();
            dowse::index_root_incremental(&index_dir, root_b.path(), &mut updater).unwrap();
        }

        let server = DowseMcpServer::new(index_dir.clone());
        // 先预热缓存（此时缓存内 Searcher 见过两个根）
        let before: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "shared_orphan_probe_token".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(before.total_hits, 2);
        let orphan_indexed_path = before
            .hits
            .iter()
            .find(|h| h.path.ends_with("orphan.md"))
            .unwrap()
            .path
            .clone();

        // 模拟 remove_root 半途崩溃：meta.json 已移除 root_b，但 Tantivy 段内仍残留 orphan.md
        let meta_path = storage.path().join("index-meta.json");
        let mut meta_val: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
        let canon_a = root_a.path().canonicalize().unwrap();
        meta_val["roots"] = serde_json::json!([canon_a]);
        std::fs::write(&meta_path, serde_json::to_vec(&meta_val).unwrap()).unwrap();

        // 1) search 必须剔除孤儿根文档并同步扣减 total_hits 至 1
        let after_search: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "shared_orphan_probe_token".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(after_search.hits.len(), 1);
        assert_eq!(after_search.total_hits, 1);
        assert!(after_search.hits[0].path.ends_with("keep.md"));

        // 2) multi_search 同样剔除孤儿根文档
        let after_multi: MultiSearchOutput = server
            .multi_search(Parameters(MultiSearchParams {
                queries: vec!["shared_orphan_probe_token".to_owned()],
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(after_multi.hits.len(), 1);
        assert_eq!(after_multi.unique_candidates, 1);

        // 3) recent_files 同样剔除孤儿根文档并同步扣减 total_hits 至 1
        let after_recent: RecentFilesOutput = server
            .recent_files(Parameters(RecentFilesParams {
                since: None,
                until: None,
                ext: None,
                kind: None,
                path_prefix: None,
                limit: Some(10),
                offset: None,
                include_excerpt: Some(true),
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(after_recent.hits.len(), 1);
        assert_eq!(after_recent.total_hits, 1);

        // 4) preview 与 read_file_chunk 均拒绝读取孤儿根路径
        let p_res = server
            .preview(Parameters(PreviewParams {
                path: orphan_indexed_path.clone(),
                query: "shared_orphan_probe_token".to_owned(),
                max_windows: None,
            }))
            .await
            .unwrap();
        assert_eq!(p_res.is_error, Some(true));

        let r_res = server
            .read_file_chunk(Parameters(ReadFileChunkParams {
                path: orphan_indexed_path,
                offset_chars: None,
                max_chars: None,
            }))
            .await
            .unwrap();
        assert_eq!(r_res.is_error, Some(true));
    }

    #[tokio::test]
    async fn mcp_from_data_dir_refuses_silent_fallback_when_config_json_is_corrupted() {
        crate::enable_fast_test_walkdir();
        let default_data = tempfile::tempdir().unwrap();
        let custom_storage = tempfile::tempdir().unwrap();
        let root_default = tempfile::Builder::new()
            .prefix("dowse-mcp-def-")
            .tempdir()
            .unwrap();
        let root_custom = tempfile::Builder::new()
            .prefix("dowse-mcp-cus-")
            .tempdir()
            .unwrap();
        std::fs::write(
            root_default.path().join("def.md"),
            "shared_cfg_split_probe default",
        )
        .unwrap();
        std::fs::write(
            root_custom.path().join("cus.md"),
            "shared_cfg_split_probe custom",
        )
        .unwrap();

        // 默认数据目录与自定义存储目录各有一份索引，验证 config.json 损坏时绝不静默回退读到默认盘旧索引（P1-04）。
        dowse::rebuild_index(&default_data.path().join("index"), root_default.path()).unwrap();
        dowse::rebuild_index(&custom_storage.path().join("index"), root_custom.path()).unwrap();

        let cfg_path = default_data.path().join("config.json");
        std::fs::write(
            &cfg_path,
            serde_json::to_vec(&json!({
                "storage_dir": custom_storage.path().to_string_lossy()
            }))
            .unwrap(),
        )
        .unwrap();

        let server = DowseMcpServer::from_data_dir(default_data.path().to_path_buf());
        let ok_res: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "shared_cfg_split_probe".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(ok_res.total_hits, 1);
        assert!(ok_res.hits[0].path.ends_with("cus.md"));

        // 注入截断损坏的 config.json：必须清空缓存并返回工具错误，绝不回退到 default_data/index。
        std::fs::write(&cfg_path, b"{\"storage_dir\":\"D:\\\\Broken").unwrap();
        let err_res = server
            .search(Parameters(SearchParams {
                query: "shared_cfg_split_probe".to_owned(),
                ..Default::default()
            }))
            .await
            .unwrap();
        assert_eq!(err_res.is_error, Some(true));
        assert!(server.searcher_cache.lock().unwrap().is_none());
    }
}
