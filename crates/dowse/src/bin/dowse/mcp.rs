//! `dowse mcp`：stdio 传输的只读 MCP server，把本地索引暴露给 AI agent。
//!
//! 安全边界（见 docs/DESIGN-M5-MCP.md 第二、三节）：
//! - 这个进程绝不碰 IndexWriter，没有任何会修改索引的工具；
//! - 每次工具调用前都对 reader 做一次 reload，读到浮窗侧最新提交的段；
//! - 索引不存在/损坏时返回结构化的工具级错误（`isError: true` + 建库指引），不 panic。

use std::ops::Range;
use std::path::PathBuf;

use dowse::{
    IndexStatus, PreviewHit, SearchHit, Searcher, SortMode, index_status as core_index_status,
};
use rmcp::handler::server::tool::{IntoCallToolResult, schema_for_output};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{
    CallToolResponse, CallToolResult, Implementation, InitializeResult, ServerCapabilities,
};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// 命中片段里高亮命中词的前后缀标记（不透出字节区间，agent 直接可读）。
const HL_OPEN: &str = "«";
const HL_CLOSE: &str = "»";

/// search 工具的默认返回条数。
const DEFAULT_SEARCH_LIMIT: usize = 10;

/// 避免失控的 agent 一次把整个索引搬进上下文。
const MAX_SEARCH_LIMIT: usize = 100;
const MAX_SEARCH_OFFSET: usize = 10_000;

const DEFAULT_READ_CHARS: usize = 4_000;
const MAX_READ_CHARS: usize = 8_000;

// ---------- 工具参数 ----------

#[derive(Debug, Deserialize, JsonSchema)]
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
    pub ext: Option<String>,
    /// 将搜索结果严格限定在该目录路径（含子目录）内部的文件，如 `"D:\\projects\\api"` 或 `"D:/projects/api"`。
    /// 自动兼容正反斜杠、大小写与 Windows `\\?\` 前缀，并强制要求精确目录分隔符边界（例如 `"D:\\docs"`
    /// 不会误命中兄弟目录 `"D:\\docs2"` 或 `"D:\\docs中文"`），免去在 `query` 中手写 `path:` 与转义反斜杠。
    /// 不需要限定目录时请省略该字段（传空串会报参数错误）
    pub path_prefix: Option<String>,
    /// 排序方式：relevance（默认，按相关度）/ mtime（按修改时间，新的在前）/
    /// size（按体积，大的在前）。非 relevance 排序下 BM25 分数没有意义，结果里
    /// 不返回 score 字段。传其它值会报参数错误
    pub sort: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreviewParams {
    /// 目标文件的完整路径，取自 search 结果里的 path 字段
    pub path: String,
    /// 定位高亮用的查询词，通常和 search 时用的一致
    pub query: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFileChunkParams {
    /// 目标文件的完整路径，必须来自 search 结果
    pub path: String,
    /// 从第几个 Unicode 字符开始，默认 0
    pub offset_chars: Option<usize>,
    /// 本次最多返回多少个 Unicode 字符，默认 4000，上限 8000
    #[schemars(range(min = 1, max = MAX_READ_CHARS))]
    pub max_chars: Option<usize>,
}

// ---------- 工具返回 ----------

// Deserialize 只给测试用（CallToolResult::into_typed 反序列化 structured_content
// 回一个具体类型来断言），运行时只往外序列化，不会反过来解。
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SearchHitOut {
    /// 命中文件的完整路径，可直接喂给文件读取/资源管理器工具
    pub path: String,
    /// BM25 相关度分数：只有 sort=relevance（默认）时才有意义并返回；按 mtime/size
    /// 排序时分数固定为 0、没有意义，这个字段整个省略（不是返回 0）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    /// 命中上下文片段，命中词用 «» 包起来
    pub snippet: String,
    /// 文件扩展名（不含点，小写），无扩展名是空串
    pub kind: String,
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
pub struct PreviewOutput {
    /// 命中上下文片段（约 1500 字），命中词用 «» 包起来
    pub snippet: String,
    /// 原文件体积（字节）
    pub size: u64,
    /// 原文件 mtime，Unix 毫秒时间戳
    pub mtime_unix_ms: i64,
    /// 文件扩展名（不含点，小写），无扩展名是空串
    pub kind: String,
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

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct IndexStatusOutput {
    /// 索引里的文档总数
    pub num_docs: u64,
    /// 已注册的索引根目录
    pub roots: Vec<String>,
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
    /// 在内置文本类型之外、额外当作文本索引的扩展名（不含点）
    pub extra_text_exts: Vec<String>,
    /// 单文件体积上限（MB），超过的文件不进索引
    pub max_file_mb: u64,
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

fn to_preview_output(hit: PreviewHit) -> PreviewOutput {
    PreviewOutput {
        snippet: mark_highlights(&hit.snippet, &hit.highlighted),
        size: hit.size,
        mtime_unix_ms: hit.mtime,
        kind: hit.ext,
    }
}

fn to_index_status_output(status: IndexStatus) -> IndexStatusOutput {
    let last_updated_unix_ms = status.last_updated.and_then(|t| {
        t.duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis() as i64)
    });
    IndexStatusOutput {
        num_docs: status.num_docs,
        roots: status
            .roots
            .into_iter()
            .map(|p| p.display().to_string())
            .collect(),
        disk_size_bytes: status.disk_size_bytes,
        last_updated_unix_ms,
        rules: IndexRulesOut {
            exclude_dirs: status.rules.exclude_dirs,
            extra_text_exts: status.rules.extra_text_exts,
            max_file_mb: status.rules.max_file_mb,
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
        "hint": "先用 `dowse index <目录>` 建一次索引",
    }))
}

/// 打开 searcher 并 reload 到最新提交的段。读取类工具的公共开场：
/// 每次请求都重新打开+reload，不缓存 Searcher 实例——浮窗侧随时可能提交新的段，
/// 常驻一个 Searcher 会读到过期数据（见 docs/DESIGN-M5-MCP.md 第二节的并发约束）。
///
/// 返回 `Err(CallToolResult)` 而不是 `Err(McpError)`：索引不可用是工具级错误，
/// 调用方直接 `return Ok(e)` 短路成功分支即可，
/// 见上面 index_unavailable_result 的说明。
fn open_and_reload(index_dir: &std::path::Path) -> Result<Searcher, CallToolResult> {
    let searcher = Searcher::open(index_dir).map_err(|e| index_unavailable_result(&e))?;
    searcher
        .reload()
        .map_err(|e| index_unavailable_result(&e))?;
    Ok(searcher)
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
}

#[tool_router]
impl DowseMcpServer {
    pub fn new(index_dir: PathBuf) -> Self {
        Self {
            source: IndexDirSource::Pinned(index_dir),
        }
    }

    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        Self {
            source: IndexDirSource::ConfigDataDir(data_dir),
        }
    }

    fn resolve_index_dir(&self) -> PathBuf {
        match &self.source {
            IndexDirSource::Pinned(path) => path.clone(),
            IndexDirSource::ConfigDataDir(data_dir) => dowse::resolve_index_dir(data_dir),
        }
    }

    #[tool(
        description = "在本地 Tantivy BM25 词法全文 + 离线截图/PDF OCR 索引里搜索（非向量语义检索），返回命中列表；命中词用 «» 标出。查询串宜用精炼的领域关键词、错误码或大写 OR 同义词组（如 `限流 OR rate limit`），避免冗长自然语言问句；支持中文文件名全拼/首字母检索、空格或逗号分隔多标签（AND）与 \"短语\"，并支持内联操作符：text:关键词 / content:关键词（仅匹配正文或图片 OCR 文字）、path:关键词（按路径分词）、mtime:>2026-01-01 / mtime:<=2026-07（按修改日期，比较符 > >= < <=，日期 YYYY-MM-DD 或 YYYY-MM）、size:>10mb / size:<500kb（按体积，单位 kb/mb/gb）、大写 OR 分组（组内为 AND）、-词 或 NOT 词 排除；带空格的操作数加引号如 text:\"dark mode\"。限定某个工作区/文件夹请优先传 path_prefix 参数（精确目录边界，无需转义反斜杠）；ext 可按扩展名过滤（逗号分隔多个）；sort 支持 relevance/mtime/size；limit/offset 翻页，total_hits 为精确匹配总数。先用 search 定位文件，再用 preview 或 read_file_chunk 阅读正文。",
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
            path_prefix,
            sort,
        }): Parameters<SearchParams>,
    ) -> Result<CallToolResult, McpError> {
        if query.trim().is_empty() {
            return Err(McpError::invalid_params("query 不能为空", None));
        }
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

        // ext 是单个逗号分隔字符串（"md" 或 "md,pdf"），按逗号拆开后走和 CLI 同一套
        // 清洗规则（crate::clean_ext_tokens 剔空串 + trim + 小写归一）。传了 ext 却拆
        // 不出任何有效扩展名（""、","、",," 之类）算参数错误：调用方想过滤却没给值，
        // 别静默放宽成"不过滤"。
        let ext_tokens: Vec<String> = match &ext {
            Some(raw) => {
                let tokens = crate::clean_ext_tokens(raw.split(','));
                if tokens.is_empty() {
                    return Err(McpError::invalid_params(
                        "ext 传了就至少要有一个有效扩展名（逗号分隔，如 \"md,pdf\"），不需要过滤就整个字段别传",
                        None,
                    ));
                }
                tokens
            }
            None => Vec::new(),
        };
        let ext_refs: Vec<&str> = ext_tokens.iter().map(String::as_str).collect();
        let ext_group = (!ext_refs.is_empty()).then_some(ext_refs.as_slice());

        let clean_path_prefix: Option<&str> = match path_prefix.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(McpError::invalid_params(
                        "path_prefix 传了就必须是非空目录路径（如 \"D:/projects/api\"），不需要限定目录就整个字段别传",
                        None,
                    ));
                }
                Some(trimmed)
            }
            None => None,
        };

        let index_dir = self.resolve_index_dir();
        let searcher = match open_and_reload(&index_dir) {
            Ok(s) => s,
            Err(tool_error) => return Ok(tool_error),
        };
        let page = searcher
            .search_paged_with_prefix(
                &query,
                limit,
                offset,
                ext_group,
                sort_mode,
                clean_path_prefix,
            )
            .map_err(|e| McpError::invalid_params(format!("查询语法有问题：{e}"), None))?;

        // 只有相关性排序下 BM25 分数才有意义；mtime/size 排序时不带 score。
        let include_score = sort_mode == SortMode::Relevance;
        json_tool_result(SearchOutput {
            hits: page
                .hits
                .into_iter()
                .map(|hit| to_search_hit_out(hit, include_score))
                .collect(),
            total_hits: page.total,
            total_docs: searcher.num_docs(),
        })
    }

    #[tool(
        description = "取某个文件在索引里命中查询词的完整上下文（约 1500 字，比 search 返回的摘要长得多），附带文件大小/修改时间/类型。path 用 search 结果里的 path 字段。",
        output_schema = schema_for_output::<PreviewOutput>(),
        annotations(title = "文件预览", read_only_hint = true)
    )]
    async fn preview(
        &self,
        Parameters(PreviewParams { path, query }): Parameters<PreviewParams>,
    ) -> Result<CallToolResult, McpError> {
        if path.trim().is_empty() {
            return Err(McpError::invalid_params("path 不能为空", None));
        }
        if query.trim().is_empty() {
            return Err(McpError::invalid_params("query 不能为空", None));
        }

        let index_dir = self.resolve_index_dir();
        let searcher = match open_and_reload(&index_dir) {
            Ok(s) => s,
            Err(tool_error) => return Ok(tool_error),
        };
        let hit = searcher
            .preview(&path, &query)
            .map_err(|e| McpError::invalid_params(format!("查询语法有问题：{e}"), None))?;

        match hit {
            Some(hit) => json_tool_result(to_preview_output(hit)),
            // 路径本身没问题（不是参数错误），是索引里当下就是找不到这篇——
            // 文件可能已被删除、或改名后索引还没重新收录。跟"索引不可用"一样，
            // 是运行时状态问题，agent 应该看得到，所以也是工具级错误。
            None => Ok(CallToolResult::structured_error(json!({
                "error": "path_not_found",
                "message": format!("索引里找不到这个路径：{path}"),
                "hint": "文件可能已被删除、改名，或改动后索引还没重新收录；可以先用 search 重新定位",
            }))),
        }
    }

    #[tool(
        description = "按 Unicode 字符分页读取某个文件的已索引正文。path 必须取自 search 结果；内容来自只读索引快照，不会直接读取任意磁盘路径。默认从 offset_chars=0 开始返回最多 4000 字，单次上限 8000；若 next_offset_chars 非空，用它继续读取下一页。",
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
        let max_chars = max_chars.unwrap_or(DEFAULT_READ_CHARS);
        if !(1..=MAX_READ_CHARS).contains(&max_chars) {
            return Err(McpError::invalid_params(
                format!("max_chars 必须在 1..={MAX_READ_CHARS} 之间"),
                None,
            ));
        }

        let index_dir = self.resolve_index_dir();
        let searcher = match open_and_reload(&index_dir) {
            Ok(s) => s,
            Err(tool_error) => return Ok(tool_error),
        };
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
            None => Ok(CallToolResult::structured_error(json!({
                "error": "path_not_found",
                "message": format!("索引里找不到这个路径：{path}"),
                "hint": "文件可能已被删除、改名，或改动后索引还没重新收录；可以先用 search 重新定位",
            }))),
        }
    }

    #[tool(
        description = "查看本地索引的概况：文档总数、已注册的索引根目录、索引落盘体积、最近一次更新时间，以及当前生效的索引规则（排除目录/追加文本扩展名/单文件体积上限）。不需要参数。",
        output_schema = schema_for_output::<IndexStatusOutput>(),
        annotations(title = "索引状态", read_only_hint = true)
    )]
    async fn index_status(&self) -> Result<CallToolResult, McpError> {
        let index_dir = self.resolve_index_dir();
        match core_index_status(&index_dir) {
            Ok(status) => json_tool_result(to_index_status_output(status)),
            Err(e) => Ok(index_unavailable_result(&e)),
        }
    }
}

#[tool_handler]
impl ServerHandler for DowseMcpServer {
    fn get_info(&self) -> InitializeResult {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("dowse", env!("CARGO_PKG_VERSION"))
                    .with_title("dowse — Local File Search")
                    .with_description("Windows 本地文件全文搜索的只读 MCP server")
                    .with_website_url("https://lter.space/dowse/"),
            )
            .with_instructions(
                "dowse 是本地 Tantivy BM25 词法全文 + Windows 离线截图/PDF/Office OCR 索引的只读 MCP 接口（非向量 embedding 语义数据库）。\
                 检索建议：\
                 1) 查询词请使用精炼的领域关键词、标识符、错误码，或用大写 `OR` 组合同义词（如 `termA OR termB`、`报销 OR 差旅 OR reimbursement`），不要把冗长的自然语言问句整句塞进 query（默认词间为 AND 合取）；文件名同时支持中文全拼与拼音首字母前缀检索。\
                 2) 若首次查询返回 0 条命中，请自动使用同义词、更短的词根、中英文双语等价词或减少 AND 词数重试，必要时调用 `index_status` 核对收录根目录与排除规则。\
                 3) 收窄范围：限定某个工作区/子目录请传 `path_prefix`（如 `\"D:/projects/api\"`，精确目录边界且无需手工转义反斜杠）；按文件类型过滤传 `ext`（如 `\"md,pdf,docx\"`）；按时间与体积边界在 query 内写 `mtime:>2026-01-01`、`size:<10mb`；仅搜正文与图片 OCR 文字写 `text:关键词`。\
                 4) 阅读流程：先用 `search` 定位候选，再用 `preview` 查看命中上下文（约 1500 字），需要完整已索引的 PDF/Office/OCR 文本时按 `next_offset_chars` 分页调用 `read_file_chunk`。本服务完全只读，建立/重建索引由用户在 dowse-app 或 `dowse index` CLI 触发。",
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_highlights_wraps_ranges_with_marks() {
        // 特意只标一个区间：clippy 的 single_range_in_vec_init 是给 vec![a..b] 这种
        // "大概率想要 0..b 里每个数"的误用场景提的，这里就是想要单个 Range，不是误用。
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

    #[tokio::test]
    async fn search_rejects_empty_query() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .search(Parameters(SearchParams {
                query: "   ".to_owned(),
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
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
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
            }))
            .await
            .expect_err("limit=0 应该报参数错误");
        assert!(err.message.contains("limit"));

        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                limit: Some(MAX_SEARCH_LIMIT + 1),
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
            }))
            .await
            .expect_err("过大的 limit 应该报参数错误");
        assert!(err.message.contains(&MAX_SEARCH_LIMIT.to_string()));

        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                limit: None,
                offset: Some(MAX_SEARCH_OFFSET + 1),
                ext: None,
                path_prefix: None,
                sort: None,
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
                limit: None,
                offset: None,
                ext: Some(String::new()),
                path_prefix: None,
                sort: None,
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

        // 索引不存在是工具级错误（Ok(CallToolResult{is_error: true, ..})），
        // 不是协议级 Err——这样 agent 才能读到具体错误文案，见 index_unavailable_result 的说明。
        let result = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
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
    async fn preview_rejects_empty_path() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .preview(Parameters(PreviewParams {
                path: "".to_owned(),
                query: "笔记".to_owned(),
            }))
            .await
            .expect_err("空 path 应该报参数错误");
        assert!(err.message.contains("path"));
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
        let index_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-mcp-test-")
            .tempdir()
            .unwrap();
        std::fs::write(
            target_dir.path().join("note.md"),
            "系统采用分布式限流器保护后端服务。",
        )
        .unwrap();
        dowse::rebuild_index(index_dir.path(), target_dir.path()).unwrap();

        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        let search_result = server
            .search(Parameters(SearchParams {
                query: "限流器".to_owned(),
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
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
        // 默认按相关度排序，score 应当带出来。
        assert!(search_out.hits[0].score.is_some());
        assert_eq!(search_out.total_hits, 1);
        assert_eq!(search_out.total_docs, 1);

        let path = search_out.hits[0].path.clone();
        let preview_result = server
            .preview(Parameters(PreviewParams {
                path: path.clone(),
                query: "限流器".to_owned(),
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
        // 没建 rules.json 时应回落到默认规则：单文件上限 20MB、排除列表非空。
        assert_eq!(status_out.rules.max_file_mb, 20);
        assert!(!status_out.rules.exclude_dirs.is_empty());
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
        // 三个对外档位映射到核心库的 SortMode；None/relevance 都是相关性排序。
        assert_eq!(parse_sort(None).unwrap(), SortMode::Relevance);
        assert_eq!(parse_sort(Some("relevance")).unwrap(), SortMode::Relevance);
        assert_eq!(parse_sort(Some("mtime")).unwrap(), SortMode::MtimeDesc);
        assert_eq!(parse_sort(Some("size")).unwrap(), SortMode::SizeDesc);
        // 未知值报参数错误，不静默回退（跟 CLI/核心库的静默回退刻意不同）。
        assert!(parse_sort(Some("bogus")).is_err());
        assert!(parse_sort(Some("mtime_desc")).is_err());
    }

    #[test]
    fn clean_ext_tokens_drops_empty_segments() {
        // 逗号分隔多个扩展名；`md,,txt` 拆出的空串被剔除。
        assert_eq!(
            crate::clean_ext_tokens("md,,txt".split(',')),
            vec!["md", "txt"]
        );
        // 单个扩展名仍然可用（向后兼容）。
        assert_eq!(crate::clean_ext_tokens("md".split(',')), vec!["md"]);
        // 空串 / 纯逗号拆完为空，代表"没给有效扩展名"。
        assert!(crate::clean_ext_tokens("".split(',')).is_empty());
        assert!(crate::clean_ext_tokens(",,".split(',')).is_empty());
        // 带空格 / 大写归一到索引里的小写无空格形态；纯空白段视同空串剔除。
        assert_eq!(
            crate::clean_ext_tokens("md, PDF".split(',')),
            vec!["md", "pdf"]
        );
        assert!(crate::clean_ext_tokens(" , ".split(',')).is_empty());
    }

    #[tokio::test]
    async fn search_rejects_unknown_sort() {
        let server = DowseMcpServer::new(PathBuf::from("does-not-matter"));
        let err = server
            .search(Parameters(SearchParams {
                query: "笔记".to_owned(),
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: Some("bogus".to_owned()),
            }))
            .await
            .expect_err("未知 sort 应该报参数错误");
        assert!(err.message.contains("sort"));
    }

    #[tokio::test]
    async fn search_supports_sort_multi_ext_and_offset() {
        let index_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-mcp-adv-")
            .tempdir()
            .unwrap();
        // 三篇都含"限流"，两种扩展名、体积不同，方便验证多扩展名过滤、按 size 排序、翻页。
        std::fs::write(target_dir.path().join("a.md"), "限流 限流 限流 aaaaaaaaaa").unwrap();
        std::fs::write(target_dir.path().join("b.md"), "限流 bb").unwrap();
        std::fs::write(target_dir.path().join("c.txt"), "限流 ccccc").unwrap();
        dowse::rebuild_index(index_dir.path(), target_dir.path()).unwrap();
        let server = DowseMcpServer::new(index_dir.path().to_path_buf());

        // 多扩展名：md,txt 三篇全中，total_hits=3，相关性排序下每条都带 score。
        let all: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: None,
                offset: None,
                ext: Some("md,txt".to_owned()),
                path_prefix: None,
                sort: None,
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(all.total_hits, 3);
        assert_eq!(all.hits.len(), 3);
        assert!(all.hits.iter().all(|h| h.score.is_some()));

        // 单扩展名仍然可用（向后兼容）：只 md 两篇。
        let md: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: None,
                offset: None,
                ext: Some("md".to_owned()),
                path_prefix: None,
                sort: None,
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(md.total_hits, 2);
        assert!(md.hits.iter().all(|h| h.kind == "md"));

        // 按 size 排序：不返回 score（跟 CLI 隐藏无意义分数一致）。
        let by_size: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: Some("size".to_owned()),
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert!(
            by_size.hits.iter().all(|h| h.score.is_none()),
            "size 排序不应带 score"
        );

        // 翻页：limit=1 分两次取，total_hits 恒为 3，两页拿到不同文档。
        let page1: SearchOutput = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: Some(1),
                offset: Some(0),
                ext: None,
                path_prefix: None,
                sort: Some("size".to_owned()),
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
                ext: None,
                path_prefix: None,
                sort: Some("size".to_owned()),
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
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(first.total_hits, 1);

        // 模拟桌面端把存储目录迁到 custom_storage 并写入 config.json，MCP 不重启即生效。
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
                limit: None,
                offset: None,
                ext: None,
                path_prefix: None,
                sort: None,
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(second.total_hits, 1);
    }

    #[tokio::test]
    async fn search_rejects_empty_path_prefix_and_scopes_directory_with_accurate_pagination() {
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

        // 空/空白 path_prefix 应明确拒绝，不能静默退化为全库搜索。
        let err = server
            .search(Parameters(SearchParams {
                query: "限流".to_owned(),
                limit: None,
                offset: None,
                ext: None,
                path_prefix: Some("   ".to_owned()),
                sort: None,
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
                ext: None,
                path_prefix: Some(slash_prefix.clone()),
                sort: Some("size".to_owned()),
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
                ext: None,
                path_prefix: Some(slash_prefix),
                sort: Some("size".to_owned()),
            }))
            .await
            .unwrap()
            .into_typed()
            .unwrap();
        assert_eq!(page2.total_hits, 2);
        assert_eq!(page2.hits.len(), 1);
        assert!(page2.hits[0].path.ends_with("b.md"));
    }
}
