---
name: dowse
description: Search the user's local files with dowse, a Windows full-text, scanned-PDF & screenshot OCR search index (Chinese + English, PDF/Office/ipynb/78+ code formats). Use this when the user asks to find a note, doc, config, screenshot, or "that file about X" on disk instead of grepping the whole filesystem.
---

# dowse：本地全盘多模态搜索（只读 MCP）

`dowse` 是一个常驻 Windows 的本地全文与离线 OCR 索引（Tantivy BM25 + jieba 分词 + 文件名中文拼音 + `Windows.Data.Pdf`/`Windows.Media.Ocr`）。浮窗应用和 `dowse watch` 负责建库与增量更新；`dowse mcp` 是严格只读的查询接口，内置**索引期密钥防火墙**（自动拦截 `.env*`、`.ssh`、`.aws`、`.kube`、`terraform.tfstate` 与私钥，放行 `.env.example`），每次调用自动重载最新分代快照。

当用户问“我硬盘上关于 XXX 的文档/代码/截图在哪”“帮我看看刚截的报错图”“总结这周写过的文档”时，优先调用这里的工具，避免让 agent 自己全盘递归或盲目 grep。

## 六个只读工具与内置 Prompts

1. **`multi_search`（语义/同义词探索首选）**：一次性传入 1–10 组中英双语、同义词、域名词或拼音缩写（如 `["报销 差旅", "reimbursement", "bxgf"]`），`<10 ms` 并行检索并以倒数排名融合（`RRF, k=60`）汇总。支持 `ext`（白名单，逗号分隔）、`exclude_ext`（排除扩展名，如 `"csv,log,json"`）、`path_prefix`（严格目录边界）、`exclude_path`（排除目录路径列表）与 `limit`，返回含 `first_line` / `first_page` 锚点。
2. **`recent_files`（零关键词时间线）**：无需查询词，按最近修改时间（`since` / `until`，如 `"30m"`、`"2h"`、`"24h"`、`"7d"` 或 `"YYYY-MM-DD"`）列出近期文件；可用 `kind="image"` 只看近期截图并直接拿回内联 OCR 文本摘录（`include_excerpt` 默认 `true`），也支持 `ext`、`path_prefix`、`limit` / `offset`。
3. **`search`（确定性单路 BM25 检索）**：支持多词/逗号 AND、`"精确短语"`、`text:` / `content:`（仅搜正文与 OCR）、`path:`、`mtime:`、`size:`、大写 `OR`、`-词`/`NOT 词` 及中文文件名全拼/首字母；支持 `ext`、`exclude_ext`、`path_prefix`、`exclude_path`、`sort`（`relevance` / `mtime` / `size`）与 `limit` / `offset`。返回中的 `total_hits` 是总命中数，`path` 与首处命中行号/页码（`first_line` / `first_page`）可直接用于后续定位。
4. **`preview`（多窗口上下文与锚点定位）**：传入 `path` 与 `query`（可配 `max_windows` 最多 24 个不重叠窗口），一次返回全文所有高相关片段（`«»` 高亮），并标注每个窗口的精确 PDF `page`、代码 `line` 与 Unicode `char_offset`。
5. **`read_file_chunk`（按锚点定量读正文）**：传入 `path`、`offset_chars`（可直接填 `preview` 返回的 `char_offset` 直跳目标页/段落）与 `max_chars`（默认 4000，上限 8000），严格只读已索引快照，**绝不打开任意未索引磁盘路径**；若 `next_offset_chars` 非空则可继续向后翻读。
6. **`index_status`（健康与规则诊断）**：无参数，返回已索引文档数、已注册根目录 `roots`、磁盘占用、最后更新时间以及当前生效的排除/密钥防火墙规则。

内置工作流 Prompts：`inspect-latest-screenshot`、`weekly-work-digest`、`deep-doc-research`。

典型调用链：**`multi_search` / `search` / `recent_files` → `preview`（拿精确 `page`/`line`/`char_offset`）→ `read_file_chunk(offset_chars=...)`（仅按需读取对应片段）**。

## 边界与注意事项

- **覆盖范围**：只覆盖用户已注册进 dowse 的目录（可用 `index_status` 的 `roots` 字段核对）。`.git`、`node_modules`、`target`、`.gitignore` 忽略产物以及 `.env*`/私钥等敏感凭据默认不会入库。
- **未建库或索引异常**：工具会返回结构化错误与 CLI 指引（`dowse index <目录>`，升级后为 `dowse roots rebuild`），不要自己猜路径重试，请提示用户先在浮窗或命令行建库。
- **只读原则**：MCP 层不提供任何写索引、改规则或删除文件工具；增量管理与规则调整由用户在桌面端或 `dowse` CLI 中完成。
- **快照语义**：`read_file_chunk` 返回的是已索引文本快照；路径未入索引时返回 `path_not_found`。
