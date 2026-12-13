[English](README.md) | 简体中文 | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Windows 本地全文、扫描件 PDF 与截图 OCR 搜索工具 —— 约 15 MB、100% 离线、一键呼出。</strong><br>
  毫秒级检索中文拼音文件名、PDF（含无文字层扫描件）/Office 文档、75+ 种代码与截图文字；支持跳进编辑器命中行，并通过只读 MCP 为 AI 编码助手提供本机多模态记忆与时间线。
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>下载 v1.4.0</strong></a> ·
  <a href="https://lter.space/dowse/">官网</a> ·
  <a href="https://lter.space/dowse/guide/">使用指南</a> ·
  <a href="https://lter.space/dowse/windows-file-content-search/">全文搜索原理</a> ·
  <a href="#ai-agent-mcp-接入">MCP 接入</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="最新版本"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="下载量"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub 星标"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI 状态"></a>
  <a href="#参与贡献与开源协议"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="开源协议"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="平台：Windows">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.89%2B%20(2024)-orange?logo=rust&logoColor=white" alt="Rust 1.89+ (2024 edition)"></a>
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP server 评分"></a>
</p>

<p align="center">
  <a href="#为什么选择-dowse">为什么选择 dowse</a> ·
  <a href="#核心特性">核心特性</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#搜索语法">搜索语法</a> ·
  <a href="#ai-agent-mcp-接入">MCP 接入</a> ·
  <a href="#性能与资源占用">性能基准</a> ·
  <a href="#架构设计">架构设计</a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.zh-CN.gif" alt="dowse 实时演示：在 opencode 代码库中输入即搜、TypeScript 代码预览、图片 OCR 预览与放大查看以及设置面板">
</p>

---

## 为什么选择 dowse

大多数 Windows 用户往往要在两类残缺工具之间来回切换：要么是只能极速搜文件名、查正文只能靠慢速按需扫描的启动器；要么是遇到中英混排就分词失准、且看不懂截图文字的笨重后台工具。

`dowse`（名字取自探水杖 *dowsing rod*）围绕三个核心目标打造原生 Windows 工具：

1. **持久化的全文内容索引** —— 将文件名（支持中文全拼与首字母）、PDF、Office、Jupyter 笔记本、75+ 种代码配置与 OCR 文字预先写入本地 Tantivy 索引，典型查询 `<15 ms` 返回。
2. **普通 PC 即可跑的截图与扫描件 PDF 离线 OCR** —— 串联系统原生 `Windows.Data.Pdf` 与 `Windows.Media.Ocr` 在本地识别 PNG/JPG/WebP/BMP 及**无文字层扫描版 PDF**（单文件最多前 25 页），0 字节额外模型体积，无需 Copilot+ NPU 或联网上传。
3. **一套本地索引，人类快捷键与编码 Agent 共用** —— 按 `Alt+\`` 呼出双主题浮窗，按 `Ctrl+Shift+Enter` 在 Cursor / VS Code 打开命中代码行，或通过升级版 `dowse mcp`（RRF 并行同义融合 `multi_search`、零关键词时间线 `recent_files`、锚点跳读与密钥防火墙）接入 Claude Code、Cursor、Claude Desktop 与 Codex。

| 能力对比 | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows 自带搜索 | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| 开源且零遥测 | ✓（`MIT / Apache-2.0`） | ✗（闭源免费软件） | ✗（闭源；界面含统计说明） | ✗（系统内置） | ✓（EPL / GPL） |
| 文件名、拼音与输入即搜 | ✓（含中文全拼 / 首字母 / 多音字） | ✓（极速 MFT 文件名索引） | ✓ | ✓ | ✓ |
| 持久化文档全文索引 | ✓（磁盘 Tantivy BM25：PDF / Office / `.ipynb` / 75+ 代码） | 1.4：按需扫描 · 1.5α：可选内存索引（建议约 1 GB 以内范围） | ✓（支持格式广） | 取决于索引位置与 IFilter | ✓（Java / C+SQLite 或 ES） |
| 截图与扫描版 PDF 离线 OCR | ✓（`Windows.Data.Pdf` + `Windows.Media.Ocr`，0 B 模型膨胀） | ✗（无原生 OCR） | 需单独的 OCR 构建版 | 取决于设备与系统版本 | DocFetcher：✗ · sist2：可选配 Tesseract |
| 中文分词与 GBK | ✓（`jieba` + BM25 + `chardetng` GBK） | —（字面 / 子串匹配） | ✓ | 有限 | DocFetcher：有限 · sist2：trigram |
| 全局浮窗与编辑器跳行 | ✓（`Alt+\`` + 页码/行号步进 + 直跳 Cursor / VS Code） | ✓（文件名窗口） | ✗（普通窗口） | ✓（`Win` 键） | ✗（Java 窗口 / 网页 UI） |
| 内置 AI MCP 与 CLI | ✓（`dowse mcp`：RRF `multi_search` / `recent_files` / 密钥防火墙 + CLI） | CLI（`es`），无内置 MCP | ✗ | ✗ | sist2：CLI / 网页，无 MCP |
| 云盘占位与密钥防护 | ✓（跳过云盘占位文件 + 阻断 `.env*` / 私钥入库） | 仅元数据，安全 | 取决于配置 | 系统托管 | ✗（可能触发云盘按需下载） |
| Windows 体积与原生度 | ✓（Rust + Tauri 2，约 `15 MB`） | ✓（轻量 C/C++） | 含 OCR 包后体积较大 | 系统内置 | Java 虚拟机 / 偏 Linux（网页 UI 或 Docker） |

**dowse 与周边工具的定位互补：**

- **与效率启动器互补（`Listary`、`Flow Launcher`、`Raycast for Windows`）**：启动器擅长应用启动、剪贴板历史与插件生态，而 `dowse` 专门维护持久化的磁盘全文、扫描版 PDF 与截图 OCR 索引，并提供文内多处命中步进（`Alt+↑/↓`）与直达 Cursor / VS Code 命中行（`Ctrl+Shift+Enter`）。
- **比 1 GB 本地向量 RAG 或裸 `filesystem` MCP 更轻量、更安全（`ripgrep-all`、Python / Ollama 向量库）**：`rga` 每次按需重扫文件，裸 `filesystem` MCP 看不懂截图与扫描件且缺乏密钥过滤，而本地向量库往往要占用上 GB 模型权重与内存/显存。`dowse` 在约 `15 MB` 原生程序内提供 `<10 ms` 的 `multi_search` RRF 同义融合、`recent_files` 时间线与 `char_offset` 定点跳读。

---

## 核心特性

| | |
|---|---|
| 🔍 **输入即搜与文件名拼音** | 前缀与中日韩单字召回配合 BM25 排序；中文文件名支持全拼与首字母检索（如 `baoxiao`、`bxgf`，覆盖 `yinhang` / `xingdong` 等常见多音字），零正文索引膨胀 |
| 📄 **全栈文档、Notebook 与 75+ 代码** | PDF、DOCX/XLSX/PPTX（带 32 MB/96 MB 防压缩炸弹内存上限）、`.ipynb` 代码与 Markdown 单元格（跳过 base64 图片噪音）、75+ 种现代代码/着色器配置（`.svelte`、`.astro`、`.kt`、`.swift`、`.zig`、`.proto`、`.tf`、`.wgsl` 等）及 `Dockerfile` / `Makefile` / `Justfile` |
| 🖼️ **截图与扫描版 PDF 离线 OCR** | 串联 `Windows.Data.Pdf` 与 `Windows.Media.Ocr` 本地提取 PNG/JPG/WebP/BMP 与**无文字层扫描版 PDF**（盖章合同、发票、通知，单文件前 25 页）文字；0 字节模型膨胀，内置 1%–800% 缩放平移查看器与高亮 OCR 抽屉 |
| 🎯 **文内命中步进与跳进编辑器行** | 通过 `1 / N` 或 `Alt+↑/↓` 在长文档多处命中之间步进，显示精确 PDF `第 14 页` 或语法着色代码 `第 86 行` 徽标，按 `Ctrl+Shift+Enter`（或点击行号胶囊）在 **Cursor / VS Code** 打开 `file:line` |
| 🪟 **启动器手感、多目录与双主题** | 冷启动支持一键勾选`桌面 / 文档 / 下载`，三栏 `Ctrl+,` 设置面板集中管理多索引目录，自动记住窗口位置与常驻置顶状态，实时切换`白昼画纸`（浅色）与`烟熏云母`（深色）双主题 |
| 🛡️ **密钥防火墙、云盘防误触与原子重建** | 索引期密钥防火墙默认拦截 `.env*`（放行 `.env.example`）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate` 与私钥（`*.pem`、`*.key`、`id_rsa`）；跳过未下载云盘占位文件；分代防崩溃重建与 `复制 → 校验 → 切换` 安全换盘 |
| 🤖 **本机多模态记忆与时间线 MCP** | 只读 `stdio` MCP 提供 `multi_search`（RRF `k=60`）、`recent_files` 时间线（`"30m"`/`"24h"`/`"7d"`）、锚点跳读 `preview` + `read_file_chunk`、3 个内置 Prompt，以及 `AI / MCP` 页签一键复制接入配置 |
| 🔒 **本地优先、零遥测** | 索引完全留在本地磁盘；零网络请求、零后台遥测，每次发布均附带可复现的 SHA-256 `checksums.txt` |

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.zh-CN.gif" alt="dowse 实景演示：输入「报销 发票」秒搜微信报销驳回截图中的 OCR 文字，放大核对细节并下切至中文 PDF 财务制度">
  <br><sub><b>微信截图 OCR + 中文 PDF 秒搜演示</b> — 输入「<code>报销 发票</code>」直接定位微信截图里的报错码与说明，展开高亮 OCR 抽屉并切到对应 PDF 规范</sub>
</p>

<p align="center">
  <img src="docs/screenshots/hero.zh-CN.png" alt="dowse 中文桌面浮窗，展示实时搜索结果与语法高亮预览">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.zh-CN.png" alt="dowse 图片 OCR 预览：支持放大查看按钮与命中词高亮的 OCR 文本抽屉">
      <br><sub><b>图片预览与 OCR 抽屉</b> — 一键放大至 1%–800% 缩放平移查看器，高亮显示命中的 OCR 识别文字</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.zh-CN.png" alt="dowse 中文三栏设置面板（通用、索引与规则、AI / MCP），支持多根目录管理、双主题切换与一键复制 MCP 配置">
      <br><sub><b>三栏设置、多目录管理与一键 MCP</b> — 实时切换白昼画纸 / 烟熏云母双主题，面板内增删重建多目录、安全换盘迁移并复制 MCP 配置</sub>
    </td>
  </tr>
</table>

---

## 快速开始

### 1. Windows 安装包（推荐）

前往 [GitHub Releases 最新版本](https://github.com/ltspace/dowse/releases/latest) 下载 `dowse_*_x64-setup.exe`（`v1.4.0` 体积约 `15 MB`，附 `checksums.txt`），运行安装后按 `Alt+\`` 呼出浮窗（首次打开可一键勾选`桌面 / 文档 / 下载`快速建库）。

安装包**会自动捆绑 `dowse` CLI sidecar 并将其添加到当前用户的 `PATH` 环境变量**，安装完成后即可在任意终端直接运行 `dowse` 和 `dowse mcp`。

> [!NOTE]
> 安装包目前未做代码签名，首次运行时 Windows SmartScreen 可能会弹出提示。点击**更多信息** → **仍要运行**即可继续，也可对照每次发布附带的 `checksums.txt` 核验 SHA-256 校验和。

### 2. 通过 Cargo 安装 CLI（Rust 1.89+）

从 Git 安装最新 `v1.4.0` 命令行版本：

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*（说明：`crates.io` 当前托管的版本为 `v0.10.0`；如需使用 `v1.4.0` 完整特性，请从 Git 或本地源码检出安装。）*

### 3. CLI 常用命令速查

```powershell
dowse index D:\docs                 # 全量分代构建索引 + OCR（防崩溃安全切换）
dowse add E:\projects               # 增量追加新的索引根目录，无需全量重建
dowse search 限流                    # 全文搜索
dowse search '"精确短语"'            # 精确短语匹配
dowse status                        # 查看索引路径、文档数量、根目录与当前生效规则
dowse rules show                    # 查看排除目录、追加扩展名、体积上限与 skip-cloud 规则
dowse rules set --skip-cloud true   # 跳过未下载到本地的云盘占位文件（默认：true）
dowse watch                         # 前台持续监听文件变更 + 后台 OCR 管线
dowse mcp                           # 启动基于 stdio 的只读 MCP 服务器
```

<details>
<summary><b>从源码构建（需要 Rust 1.89+ 与 Node.js LTS）</b></summary>

Tauri 桌面端将 `dowse` CLI 作为外部 sidecar 打包（`crates/dowse-app/src-tauri/binaries/dowse-x86_64-pc-windows-msvc.exe`），因此在执行 `npx tauri build` 前必须先编译并复制 CLI 可执行文件：

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# 1. 编译 CLI sidecar 并复制到 Tauri externalBin 期望的路径
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe

# 2. 构建 Tauri 2 + Svelte 5 浮窗安装包
cd crates\dowse-app
npm install
npx tauri build
```

生成的 NSIS 安装包位于 `target\release\bundle\nsis\` 目录下。

</details>

---

## 搜索语法

桌面浮窗、CLI 命令行与 MCP 服务器共用同一套查询引擎：

| 语法 | 行为说明 | 示例 |
|---|---|---|
| 空格、`,` 或 `，` | 多词 AND 组合（引号内的逗号按字面量保留） | `quarterly budget`、`"dog", "cat"` |
| `"..."` | 精确短语匹配 | `"rate limiter"`、`"精确短语"` |
| `text:` / `content:` | 仅匹配正文与图片 OCR 文字（排除纯文件名命中） | `text:deadline`、`content:"dark mode"` |
| `path:` | 路径分词匹配（文件名或上层目录） | `path:reports`、`path:"my docs"` |
| `mtime:` | 修改时间筛选（`>`、`>=`、`<`、`<=`；UTC 格式 `YYYY-MM-DD` 或 `YYYY-MM`） | `mtime:>2026-01-01`、`mtime:<=2026-07` |
| `size:` | 文件大小筛选（`>`、`>=`、`<`、`<=`；单位 `b`、`kb`、`mb`、`gb`） | `size:>10mb`、`size:<500kb` |
| `OR` / `-term` / `NOT` | 大写 `OR` 表示或逻辑；`-term` 或大写 `NOT term` 表示排除 | `path:a foo OR path:b bar`、`proposal -draft` |
| `ext:` | 按单个文件扩展名过滤 | `deployment ext:md` |
| 中文文件名全拼 / 首字母 | 匹配中文文件名（覆盖常见多音字，零正文索引膨胀） | `bxgf`、`baoxiao`、`yinhang` |

## 浮窗操作与快捷键

浮窗会自动记住拖拽后的窗口位置（可在设置中一键重置）、夹紧至当前显示器工作区的窗口尺寸、常驻图钉状态、双栏分隔比例以及最近 10 条本地搜索历史。结果每 50 条一页（`‹ 1 / N ›`），右侧预览标注 PDF `第 N 页` 或语法着色代码 `第 N 行` 胶囊，右键任意结果行可弹出资源管理器风格菜单。

| 快捷键 | 操作 |
|---|---|
| `Alt+\`` | 呼出 / 隐藏浮窗（可在设置中改键） |
| `F11`（或最大化按钮 / 双击标题栏） | 最大化 / 还原窗口 |
| `↑` / `↓` | 选中结果（到达当前页首尾时自动跨越 50 条分页边界） |
| `Alt+↑` / `Alt+↓` | 在当前文档或代码的多处命中窗口（`1 / N`）之间跳转 |
| `Enter` | 打开文件（或复用高亮的最近搜索记录） |
| `Ctrl+Shift+Enter`（或点 `第 N 行` 胶囊） | 在 **Cursor** 或 **VS Code** 中直接打开对应的 `file:line` |
| `Ctrl+Enter` | 在资源管理器中定位文件 |
| `Ctrl+C` | 复制完整文件路径 |
| `Delete` | 从最近搜索记录中删除所选条目 |
| `Ctrl+P` / `Ctrl+S` | 切换文件类型筛选（`全部` / `文档` / `代码` / `图片`） / 切换排序方式 |
| `Ctrl+D` | 固定 / 取消固定窗口置顶 |
| `Ctrl+,` / `Ctrl+/` | 打开三栏设置面板（`通用` / `索引与规则` / `AI / MCP`） / 快捷键速查表 |
| `Esc` | 关闭图片缩放查看器 / 弹窗 / 右键菜单，或隐藏浮窗 |

---

## AI Agent MCP 接入

`dowse mcp` 通过 `stdio` 将你的本地 Tantivy 索引变成编码 Agent 的**本机多模态记忆与近期工作时间线** —— 严格只读，每次调用针对活跃分代重载 reader 并自动跟随 `storage_dir` 换盘迁移（`config.json` 或 `DOWSE_INDEX_DIR`），与桌面端或 `dowse watch` 并行零写入竞争。

**为什么比 1 GB 本地向量 RAG 和裸 `filesystem` MCP 更好用：**

- **`multi_search`（RRF 并行同义词融合）**：由大模型单次展开 3–8 组中英双语/同义检索词，Dowse 在 `<10 ms` 内并行检索并通过倒数排名融合（`RRF, k=60`）合并排序 —— 零显卡、零 1 GB 向量模型开销即可跨 Office、盖章扫描件、截图与代码完成同义召回。
- **锚点跳读（`preview` → `page` / `line` / `char_offset` → `read_file_chunk`）**：`preview` 返回文内所有命中窗口及其精确 PDF 页码、代码行号与 Unicode `char_offset`，Agent 可通过 `read_file_chunk(offset_chars=...)` 直奔长 PDF 第 94 页，省下约 90% 无关上下文 Token。
- **`recent_files` 零关键词时间线**：按 `"30m"`、`"24h"`、`"7d"` 查询近期修改文件（可筛 `kind="image"`、`ext` 或 `path_prefix`）并内联返回 OCR/正文摘要 —— 让 Agent 轻松处理*“帮我修一下刚截的这张报错图”*或*“根据本周改过的文档和表格写周报”*。
- **密钥防火墙与内置 MCP Prompts**：只读 Tantivy 快照隔离（`read_file_chunk` 绝不打开任意未索引磁盘路径）配合索引期密钥防火墙，硬性阻断 `.env*`（放行 `.env.example`）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate` 与私钥（`*.pem`、`*.key`、`id_rsa`）入库；自带 3 个开箱即用 Prompt（`inspect-latest-screenshot`、`weekly-work-digest`、`deep-doc-research`），并可在设置 `AI / MCP` 页签一键复制接入配置。

**Claude Code 与 Codex（一行命令接入）：**

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

**Cursor / Claude Desktop / 通用 MCP 客户端（`mcpServers` JSON 配置）：**

```json
{
  "mcpServers": {
    "dowse": {
      "command": "dowse",
      "args": ["mcp"]
    }
  }
}
```

| 工具名称 | 用途 | 核心能力与参数 |
|---|---|---|
| `multi_search` | RRF 并行同义词融合 | 单次传入 3–8 组查询词，`<10 ms` 完成 `RRF (k=60)` 融合排序；支持 `ext`、`path_prefix`、`limit` |
| `recent_files` | 零关键词工作时间线 | `since`（`"30m"`、`"24h"`、`"7d"` 等）、`kind`（`"image"` / `"doc"` / `"code"`）、`ext`、`path_prefix`，附内联 OCR/正文摘要 |
| `search` | 确定性 BM25 全文检索 | `query`、`path_prefix`（严格目录边界）、逗号多扩展名 `ext`、`sort`（`relevance` / `mtime` / `size`）、`limit` / `offset`、`total_hits` |
| `preview` | 锚点定位命中预览 | 返回文内 `«»` 高亮命中窗口及精确 PDF `page`、代码 `line`、Unicode `char_offset`、字节体积、`mtime_unix_ms`、`kind` |
| `read_file_chunk` | 快照锚点跳读 | `offset_chars` + `max_chars`（`1..=8000`），严格从已索引快照读取 —— 绝不访问任意未索引磁盘路径 |
| `index_status` | 索引与防火墙状态 | `num_docs`、`roots`、`disk_size_bytes`、`last_updated_unix_ms` 与生效中的排除及密钥过滤规则 |

---

## 支持格式与中文处理

- **纯文本、配置、着色器与源代码（75+ 内置扩展名 + 无后缀开发文件 + 自定义 `extra_text_exts`）**：
  - 内置 78 种扩展名：`txt`、`md`、`markdown`、`rst`、`adoc`、`tex`、`org`、`log`、`csv`、`tsv`、`json`、`toml`、`yaml`、`yml`、`ini`、`cfg`、`conf`、`properties`、`xml`、`html`、`htm`、`css`、`scss`、`sass`、`less`、`sql`、`graphql`、`gql`、`proto`、`tf`、`tfvars`、`hcl`、`nix`、`cmake`、`gradle`、`sh`、`ps1`、`psm1`、`psd1`、`bat`、`cmd`、`rs`、`py`、`go`、`java`、`kt`、`kts`、`swift`、`dart`、`zig`、`scala`、`r`、`js`、`mjs`、`cjs`、`ts`、`mts`、`cts`、`jsx`、`tsx`、`c`、`h`、`cpp`、`hpp`、`cs`、`rb`、`php`、`lua`、`vue`、`svelte`、`astro`、`glsl`、`wgsl`、`hlsl`、`gitignore`、`dockerignore`、`editorconfig`。
  - 无扩展名开发文件：`Dockerfile`、`Containerfile`、`Makefile`、`GNUmakefile`、`Justfile`、`Procfile`、`Rakefile`、`Gemfile`、`Vagrantfile`、`Jenkinsfile`。
  - 通过 `chardetng` 自动探测编码，准确解码 UTF-8 BOM 及传统中文 **GBK** 文档。
- **文档与 Notebook**：
  - **PDF（`.pdf`）** —— 带文字层的 PDF 通过 `pdf-extract` 按页提取正文并保留精确页码；无文字层的**纯图片扫描版 PDF**自动回落至 `Windows.Data.Pdf` + `Windows.Media.Ocr` 后台逐页渲染识别（单个扫描 PDF 最多识别前 **25 页**，0 字节捆绑模型膨胀）。
  - **Office Open XML（`.docx`、`.xlsx`、`.pptx`）** —— 流式 XML 解析抽取正文，内置防压缩炸弹内存上限（单条目 32 MB / 整包 96 MB；不支持旧版二进制 `.doc` / `.xls` / `.ppt` 及加密文档）。
  - **Jupyter Notebook（`.ipynb`）** —— 仅提取 `code` 与 `markdown` 单元格源码，彻底跳过内嵌 base64 图片/HTML 输出噪音。
- **图片（离线 OCR）**：支持 `.png`、`.jpg`、`.jpeg`、`.webp`、`.bmp`（单文件上限 `20 MB`），通过 `Windows.Media.Ocr` 本地识别。安装 `zh-Hans` 系统语言包即可离线覆盖中英混排截图与扫描件。
- **默认安全防护与密钥防火墙**：自动跳过 `node_modules`、`target`、`.git`、`.venv`、`__pycache__`、以 `.` 开头的隐藏目录、超过 `20 MB` 的大文件（可配置）及 OneDrive / iCloud / Synology Drive 云盘脱机占位文件；同时内置硬性密钥防火墙，默认阻止 `.env*`（放行 `.env.example`）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate` 与私钥（`*.pem`、`*.key`、`id_rsa`）进入索引。

---

## 性能与资源占用

| 指标 | 实测结果 | 测试范围与说明 |
|---|---|---|
| **Windows 安装包体积（`v1.4.0`）** | **约 15 MB**（`v1.3.0` 实测 `14.66 MiB`，`0 B` 捆绑 OCR/向量模型） | NSIS `dowse_*_x64-setup.exe`（含桌面浮窗 + CLI/MCP sidecar） |
| **热索引交互与 MCP 检索延迟** | **词法检索 `<15 ms`** · **RRF 多路融合 `<10 ms`** | 常驻本机 Tantivy 快照下的输入即搜与 `multi_search`（`RRF, k=60`） |
| **纯文本索引构建（10,000 文件 / 437.7 MB）** | **10.0–10.6 s** | 已验证的 CLI 基准（`v0.7.0`，i7-13700K / 64 GB 内存） |
| **文本 + OCR 构建（15,100 文件，含 5,100 张图片）** | **~46.6 s**（单遍完成） | 全部 5,100 张图片均在同一遍内联完成 OCR，无挂起二遍任务 |
| **CLI 冷进程查询（15,100 篇文档索引）** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | 含进程启动 + 打开索引开销，覆盖单词、中英文短语、`ext:` 及零结果查询 |
| **全量建索引峰值工作集内存** | **~327 MB** | 15,100 篇文档全量构建期间测得 |

<details>
<summary><b>基准测试方法与版本说明</b></summary>

- 上述语料基准数据来自 `dowse 0.7.0` 的单机可复现 CLI 测试（2026-07-12，Intel Core i7-13700K / 24 逻辑核 / 64 GB RAM），测试语料包含 10,000 份文本文件（437.66 MB）与 5,100 张 480×200 合成 PNG 图片（89.8 MB），其中单张图片孤立 OCR 平均约 170 ms，纯文本索引/语料体积比为 `0.36`。
- 版本说明：自 `v0.7.0` 之后，`dowse` 引入了 schema `v6`（专用于确定性输入即搜召回的 `name_chars` / `content_chars` / edge-ngram 前缀字段）、分代原子重建，以及 `v1.3.0` 内存级 WinRT OCR 流；这些新改动尚未在同一份语料上重跑全量基准。

</details>

---

## 架构设计

```text
                 ┌──────────────────────────────────────────────┐
                 │                    dowse                      │
                 │  库核心：tantivy BM25 + RRF · jieba 与拼音 ·   │
                 │  chardetng · 密钥防火墙 · 抽取器               │
                 │  (75+ 代码/pdf/docx/xlsx/pptx/ipynb) ·        │
                 │  Windows.Data.Pdf + Windows.Media.Ocr         │
                 │  ──────────────────────────────────────────   │
                 │  CLI + MCP server（默认 `cli` feature）        │
                 └──────────────────────┬───────────────────────┘
                                        │ 库 API
                                        │ (default-features = false)
                                ┌───────┴────────┐
                                │    dowse-app    │
                                │ Tauri 2+Svelte5 │
                                └────────────────┘
```

- **双 crate 结构**：`dowse` 同时提供核心索引/检索库以及 CLI 与 MCP 二进制（由 `cli` feature 门控）；`dowse-app` 是基于 Tauri 2 + Svelte 5 的桌面浮窗应用，严格仅以库形式依赖核心层（`default-features = false`）。
- **两级索引更新机制**：运行期通过文件系统事件（500 ms 防抖合批）增量更新，启动时结合 `mtime`/体积进行对账补齐。在具备管理员权限的 NTFS 卷上，两级机制透明升级为 MFT 直读 + USN Journal；全量重建会在独立分代目录内完成构建与校验，确认无误后再原子切换 `active_generation`。

---

## 路线图

| # | 里程碑 | 状态 |
|---|---|---|
| 1 | CLI 索引与检索：中文分词、GBK 编码探测、结果高亮 | ✅ 完成 |
| 2 | 桌面浮窗：全局快捷键、无边框不透明面板、全键盘导航 | ✅ 完成 |
| 3 | 增量索引：文件变更监听、启动对账补齐 | ✅ 完成 |
| 4 | 离线 OCR 管线：截图文字入索引 + 放大查看器 | ✅ 完成 |
| 5 | 面向 AI Agent 的只读 MCP 服务器 | ✅ 完成 |
| 6 | NTFS MFT / USN Journal 快速路径 | ✅ 完成 *（管理员快速路径未经真机硬件验证 —— 见[设计文档](docs/DESIGN-M6-NTFS快速层.md)）* |
| 7 | 多根索引、分代原子重建、存储迁移、跳过云盘占位文件 | ✅ 完成（`v0.9.0`–`v1.3.0`） |
| 8 | 扫描版 PDF 离线 OCR、文件名拼音、文内步进与编辑器跳行、RRF `multi_search` + `recent_files` MCP 与密钥防火墙 | ✅ 完成（`v1.4.0`） |
| 9 | 语义搜索（向量嵌入、混合排序） | 🔍 探索中 |

## 技术栈与设计文档

- **技术栈**：Rust（2024 edition） · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba & pinyin · chardetng · Tauri 2 · Svelte 5 · `Windows.Data.Pdf` & `Windows.Media.Ocr` · Win32（MFT / USN Journal）
- **设计文档（中文）**：
  - [M2 — 浮窗](docs/DESIGN-M2-浮窗.md) · [M3 — 增量索引](docs/DESIGN-M3-增量索引.md) · [M4 — OCR 管线](docs/DESIGN-M4-OCR管线.md) · [M5 — MCP 服务器](docs/DESIGN-M5-MCP.md) · [M6 — NTFS 快速层](docs/DESIGN-M6-NTFS快速层.md) · [M7 — 多根索引](docs/DESIGN-M7-多根索引.md)

## 隐私政策

你的索引与设置数据严格保存在本地机器上（默认为 `%LOCALAPPDATA%\dowse\data`，也可在设置中迁移至任意本地文件夹）。软件零网络请求、零遥测——可通过资源监视器或防火墙自行核验。每个发布版本均随附 `checksums.txt`（SHA-256）供校验下载完整性。完整条款请参阅 [PRIVACY.md](PRIVACY.md)。

## 参与贡献与开源协议

欢迎提交 PR、缺陷反馈与功能建议 —— 请参阅 [CONTRIBUTING.md](CONTRIBUTING.md)。

本项目采用 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 双重开源协议，你可任选其一。

## 一点想法

童年时我只有一部酷派手机。没有网络的大把时间里，我会点开文件管理器，一个个研究里面的文件和它们的构成，却总被那些散落各处、又不知内容为何的文件弄得一头雾水。

大学时买了台威联通 NAS，才发现世界上有 Qsirch 这么好用的东西，可它只活在 NAS 里，没有 Windows 版。

screenpipe 珠玉在前，像是黑镜第一季第三集《The Entire History of You》里记忆颗粒的初级版本。它很未来，很后现代，几乎是人在本地搜索这件事上的终极形态，但对当下的世界来说太重了。

所以我做了 dowse。

科幻电影《她》像一则预言，不远的将来，AI 会接管我们的个人电脑。dowse 受此启发，也提供 MCP 接口供 AI 调用，只不过检索的是你自己的文件，在你自己的机器上。

如果你也有点强迫症、喜欢整理、对自己的文件系统有很强的掌控欲，那这个软件很适合你。性能和美感，是我同样在意的东西。

---

<p align="center">
  如果 dowse 帮你更快找到了重要内容，欢迎在 GitHub 点亮 ⭐ 支持，或前往 <a href="https://github.com/ltspace/dowse/issues">Issues 反馈交流</a>。
</p>
