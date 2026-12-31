[English](../../README.md) | 简体中文 | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="../../crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>搜 PDF、Office 文档、代码和截图里的文字。约 15 MB 的 Windows 应用，断网也能用，你自己用，也给 AI 助手用。</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>下载 v1.5.3（约 15 MB）</strong></a> ·
  <a href="https://lter.space/dowse/">官网</a> ·
  <a href="https://lter.space/dowse/guide/">使用指南</a> ·
  <a href="https://lter.space/dowse/windows-file-content-search/">Windows 搜索方法</a> ·
  <a href="#30-秒快速上手">MCP 接入</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="最新版本"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="下载量"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub 星标"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI 状态"></a>
  <a href="#隐私与开源协议"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="开源协议"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="平台：Windows">
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP server 评分"></a>
</p>

<p align="center">
  <img src="../screenshots/demo.zh-CN.gif" alt="dowse 实时演示：在 opencode 代码库中输入即搜、代码高亮预览、图片 OCR 与放大查看以及设置面板">
</p>

---

## 30 秒快速上手

### 桌面端（随时按 `` Alt+` ``）

1. 从 **[GitHub Releases](https://github.com/ltspace/dowse/releases/latest)** 下载 `dowse_*_x64-setup.exe`（约 `15 MB`）。
2. 安装后按 **`` Alt+` ``** 呼出浮窗，勾选**桌面 / 文档 / 下载**或任意工作目录，就能开始搜。
3. 安装包会一并装好 `dowse` CLI 和 `dowse mcp`，并加入用户 `PATH`，终端和 AI 客户端里都能调用。

> [!NOTE]
> 安装包还没有代码签名。首次运行如果被 Windows SmartScreen 拦下，点**更多信息 → 仍要运行**；也可以用发布页的 `checksums.txt` 核对 SHA-256。

### 一行命令接入 AI Agent（`dowse mcp`）

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

<details>
<summary><b>Antigravity / Claude Desktop JSON 配置 · Cargo 安装 · 从源码构建</b></summary>

**Antigravity / Claude Desktop（`mcpServers` JSON）：**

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

**用 Cargo 安装最新 CLI（Rust 1.89+）：**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*（`crates.io` 上目前还是 `v0.10.0`；要用 `v1.5.3` 及以后的功能，请从 Git 或本地源码安装。）*

**从源码构建桌面端与 CLI（需要 Rust 1.89+ 与 Node.js LTS）：**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## 为什么用 dowse

### 1. 截图和扫描版 PDF 里的字，断网也能搜

聊天里存下的报错截图，文件名往往只剩一串日期；扫描出来的 PDF，里面没有能选中的文字。只认文件名的搜索工具，看不到它们写了什么。dowse 在后台调用 Windows 自带的文字识别提取文字（扫描版 PDF 识别前 25 页）。识别在本机完成，图片和文字都留在你的硬盘上；用的是系统现成的能力，普通 Windows 电脑就能跑，不挑 Copilot+ PC。

<p align="center">
  <img src="../screenshots/demo-ocr-pdf.zh-CN.gif" alt="dowse 实景演示：输入「报销 发票」秒搜微信报销驳回截图中的 OCR 文字，放大核对细节并下切至中文 PDF 财务制度">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../screenshots/ocr-preview.zh-CN.png" alt="dowse 图片 OCR 预览：1%–800% 缩放查看器与高亮 OCR 文本抽屉">
      <br><sub><b>1%–800% 放大看图与文字提取</b> — 小字放大核对，一键复制图中文字</sub>
    </td>
    <td width="50%" align="center">
      <img src="../screenshots/settings.zh-CN.png" alt="dowse 三栏设置面板（通用、索引与规则、AI / MCP）">
      <br><sub><b>三栏设置（<code>Ctrl+,</code>）</b> — 主题、80%–150% 字号缩放、跳行编辑器、多文件夹、一键接入 AI</sub>
    </td>
  </tr>
</table>

### 2. 按 `` Alt+` `` 预览原文，一键跳到编辑器对应行

文件名可以用全拼或首字母搜（`baoxiao`、`bxgf`），中英文混排和旧版 GBK 编码的文件也能搜。长文档里有多处命中时，用 `Alt+↑/↓` 逐个切换，每处都标出 PDF `第 N 页` 或带语法高亮的 `第 N 行`。按 **`Ctrl+Shift+Enter`**，会在你选定的编辑器里打开 `file:line`，支持 VS Code、Antigravity IDE、Cursor、Windsurf、Trae、Zed、Sublime Text、Notepad++、JetBrains 系列 IDE 和任意自定义程序。高分屏下可以用 `Ctrl+=` / `Ctrl+-` 单独调界面字号（`80%`–`150%`）。

担心大代码仓拖慢电脑、占满硬盘？dowse 默认遵守 **`.gitignore` / `.dowseignore`**，超大的 CSV 和日志只读**前 32 KB**，网盘里还没下载到本地的占位文件会跳过。另有 **4 套目录规则预设**，可以导出成 JSON 分享；加目录之前，可以先用 `dowse inspect` 估一下会收录多少。

<p align="center">
  <img src="../screenshots/hero.zh-CN.png" alt="dowse 中文桌面浮窗，展示实时搜索结果、语法高亮预览、文内命中步进与行号跳转胶囊">
</p>

### 3. 一行命令接给 Claude Code / Codex / Antigravity，毫秒级查本机资料

AI 助手找本机资料，要么在硬盘上一个个文件地 grep，要么得先部署上 GB 的本地向量库。接入只读的 `dowse mcp` 后，它查的是你已经建好的索引，可以处理这样的请求：

- *“帮我修一下刚刚截的那张报错图。”*（`3.25 ms` 按修改时间找到最新截图，连同图中文字一起返回）
- *“找出我电脑里和限流有关的 PDF 方案和对应代码实现。”*（`<10 ms` 并发同义词检索，给出所在页码和代码行号）
- *“根据这周改过的文档帮我起草周报。”*（内置 `weekly-work-digest` Prompt）

**26 个真实项目、9,911 份文件实测（Windows）：**

| 搜索场景 | 不用 Dowse | 使用 Dowse | 速度提升 |
|---|---|---|---|
| **搜单个代码项目** | `25,932 ms` | **`5.8 ms`** *（一次搜全 26 仓）* | **4,500×** |
| **跨 25 个项目搜索** | `4,789 ms` | **`5.8 ms`** | **830×** |
| **搜 230 张截图里的字** | `14,713 ms` *（0 命中）* | **`4.6 ms`** | **3,170×** |
| **搜 PDF 里的正文** | `0 命中` | **`3.5 ms`** | **直接命中** |

[查看完整测试方法、Token 节省对比与原始数据 →](../BENCHMARKS.md)

**只读，也不碰敏感文件。** `read_file_chunk` 只读已经收录的内容，读不到你没添加的目录。以下文件默认不收录：`.env*`（`.env.example` 除外）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate` 和私钥（`*.pem`、`*.key`、`id_rsa`）。

---

## 和常见搜索工具的区别

| | dowse | Everything | Windows 自带搜索 | 本地向量 RAG / 裸 grep |
|---|---|---|---|---|
| **开源 / 遥测** | 开源（MIT / Apache-2.0），没有遥测 | 闭源免费软件 | 系统内置，不开源 | 视方案而定 |
| **搜文档和代码内容** | 支持，本地持久索引，`<15 ms` | 1.4 按需扫描 / 1.5α 放在内存 | 取决于 IFilter | 现扫很慢，或要上 GB 的模型 |
| **截图与扫描 PDF 里的字** | 支持，Windows 自带文字识别（扫描 PDF 识别前 25 页） | 不支持 | 基本不可用 | 要另搭 OCR |
| **全局浮窗与编辑器跳行** | `` Alt+` `` 浮窗，跳到自选编辑器的对应行 | 只有文件名窗口 | `Win` 键面板 | 只有命令行 / API |
| **接入 AI** | 只读 MCP，默认不收录 `.env*` 和私钥 | 只有 `es` 命令行 | 不支持 | grep 会读到密钥，向量库吃显存 |
| **体积** | 安装包约 15 MB | 很小 | 系统自带 | 1 GB+ 模型与运行时 |

---

## 进阶参考（点击展开）

<details>
<summary><b>全部快捷键与搜索语法</b></summary>

| 快捷键 | 操作 |
|---|---|
| `` Alt+` `` | 呼出 / 隐藏浮窗（可在设置中改键） |
| `Ctrl+Shift+Enter`（或点 `第 N 行` 胶囊） | 在设置好的编辑器中打开 `file:line` |
| `Alt+↑` / `Alt+↓` | 在同一文件的多处命中（`1 / N`）之间跳转 |
| `↑` / `↓` / `Enter` | 上下选择（自动跨 50 条分页） / 用默认程序打开 |
| `Ctrl+Enter` / `Ctrl+C` | 在资源管理器中定位 / 复制完整路径 |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | 筛选类型（`全部`/`文档`/`代码`/`图片`） / 排序 / 固定置顶 |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | 最大化 / 打开设置 / 快捷键速查 / 关闭或收起 |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 缩放界面字号（`80%`–`150%`，小键盘也可用） / 重置为 `100%` |

**查询语法（桌面端、CLI、MCP 通用）：**

| 语法 | 效果 | 示例 |
|---|---|---|
| 空格、`,` 或 `，` | 多个词同时命中（引号内的逗号按字面处理） | `季度 预算`、`"dog", "cat"` |
| `"..."` | 精确短语匹配 | `"rate limiter"`、`"精确短语"` |
| `text:` / `content:` | 只搜正文与图片 OCR 文字（不算纯文件名命中） | `text:deadline`、`content:"dark mode"` |
| `path:` / `ext:` | 匹配路径中的词 / 限定扩展名 | `path:reports ext:md` |
| `mtime:` / `size:` | 按修改时间、文件大小筛选（`b`/`kb`/`mb`/`gb`） | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-词` / `NOT` | 大写 `OR` 表示“或” / 排除关键词 | `a OR b`、`方案 -草稿` |
| 中文文件名拼音 | 全拼或首字母匹配（含常见多音字） | `bxgf`、`baoxiao`、`yinhang` |

</details>

<details>
<summary><b>CLI 常用命令、规则预设与支持格式</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # 干跑体检：秒级预估收录体积与大户目录/文件
dowse add E:\projects --gitignore true --ocr false  # 增量追加根目录并独立指定 .gitignore / OCR 开关
dowse index D:\docs                                 # 全量分代构建索引 + OCR（防崩溃切换）
dowse roots list                                    # 查看或修改各已注册根目录的独立策略
dowse rules preset list                             # 查看内置预设（code-workspace/docs-archive/hybrid/minimal-clean）
dowse rules preset apply code-workspace             # 套用内置预设，或使用 export/import 分享单文件 JSON
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse search 'text:限流 ext:md,rs'                   # 命令行检索
dowse status                                        # 查看索引位置、文档数、根目录与当前规则
dowse watch                                         # 前台文件监听 + 后台 OCR 管线
dowse mcp                                           # 启动基于 stdio 的只读 MCP 服务
```

- **支持格式**：PDF（内嵌文本；纯图片扫描件离线 OCR 前 25 页）、Office Open XML（`docx` / `xlsx` / `pptx`，带 32 MB/96 MB 防压缩炸弹上限）、Jupyter `.ipynb` 单元格（跳过 base64 图片）、78 种代码/配置/着色器扩展名（`rs`、`py`、`ts`、`svelte`、`astro`、`tf`、`wgsl` 等）、无后缀的 `Dockerfile` / `Makefile` / `Justfile`、用 `chardetng` 识别 UTF-8 BOM 与 **GBK**，以及 PNG/JPG/WebP/BMP 离线 OCR。
- **默认跳过**：`.git`、`node_modules`、`target`、`.venv`、`__pycache__`、`.gitignore` / `.dowseignore` 忽略项、`exclude_exts`、超出上限的纯文本（默认只收录前 32 KB）、云盘未下载的占位文件，以及 `.env*` / 私钥等凭据。

</details>

<details>
<summary><b>MCP 工具、内置 Prompt 与性能实测</b></summary>

| 工具 | 用途 | 核心能力 |
|---|---|---|
| `multi_search` | RRF 并行同义词融合 | `<10 ms` 融合 1–10 组查询（`k=60`），支持 `ext`、`exclude_ext`、`path_prefix`、`exclude_path`、`first_line`/`first_page` |
| `recent_files` | 按时间线查，不用关键词 | 按 `"30m"`/`"24h"`/`"7d"` 查近期变更，支持 `kind="image"`/`"text"`、内联 OCR/正文摘要 |
| `search` | 确定性 BM25 检索 | 全语法 + 严格目录边界 `path_prefix`、`exclude_path`、`ext`/`exclude_ext`、排序与 `first_line`/`first_page` 锚点 |
| `preview` | 多窗口锚点定位 | 返回文内所有 `«»` 高亮窗口及精确 `page`、`line`、Unicode `char_offset` |
| `read_file_chunk` | 快照锚点跳读 | `offset_chars` + `max_chars`（`1..=8000`），仅读已索引快照，省约 90% 上下文 Token |
| `index_status` | 索引与规则诊断 | 文档总数、已注册根目录、磁盘占用与生效中的排除及密钥防火墙规则 |

设置页 `Ctrl+, → AI / MCP` 内置 3 个 Prompt：`inspect-latest-screenshot`、`weekly-work-digest`、`deep-doc-research`。

| 指标 | 实测结果 | 测试说明 |
|---|---|---|
| **Windows 安装包（`v1.5.3`）** | **约 15 MB**（`0 B` 捆绑模型） | NSIS 安装包（桌面浮窗 + CLI/MCP sidecar） |
| **热索引交互与 MCP 延迟** | **词法 `<15 ms`** · **RRF 融合 `<10 ms`** | 本机 Tantivy 快照（`RRF, k=60`） |
| **CLI 纯文本构建（1 万文件 / 437.7 MB）** | **10.0–10.6 s** | `v0.7.0` CLI 基准（i7-13700K / 64 GB 内存） |
| **CLI 文本 + OCR（1.51 万文件，含 5,100 图）** | **~46.6 s**（单遍，峰值 **~327 MB** 内存） | schema `v6` 与分代重建前基准，供量级参考 |

</details>

<details>
<summary><b>架构设计、设计文档与路线图</b></summary>

- **双 crate 架构**：`dowse`（Tantivy BM25 + RRF 核心、`jieba`/拼音、`chardetng`、抽取器、密钥防火墙、WinRT OCR、CLI 与 MCP）+ `dowse-app`（Tauri 2 + Svelte 5 桌面浮窗，只通过库 API 调用核心层）。
- **两级索引更新**：运行时监听文件变化（`500 ms` 防抖合批），启动时再对账；有管理员权限的 NTFS 卷会切到 MFT / USN Journal。全量重建按代原子切换（`active_generation`），换盘迁移走 `复制 → 校验 → 切换`。
- **设计文档（中文）**：[M2 — 浮窗](../DESIGN-M2-浮窗.md) · [M3 — 增量索引](../DESIGN-M3-增量索引.md) · [M4 — OCR 管线](../DESIGN-M4-OCR管线.md) · [M5 — MCP 服务器](../DESIGN-M5-MCP.md) · [M6 — NTFS 快速层](../DESIGN-M6-NTFS快速层.md) · [M7 — 多根索引](../DESIGN-M7-多根索引.md)
- **路线图**：`v1.5.3` 已发布 M1–M8、工作区防污染、规则预设、`inspect`、单根策略、自选编辑器跳行与多目录体验打磨 · 探索中：语义向量混合检索。

</details>

---

## 隐私与开源协议

索引和配置只存在你的电脑上（默认在 `%LOCALAPPDATA%\dowse\data`，可在设置里迁到其他盘）。dowse 不发网络请求，也不收集遥测；每个版本都附带 SHA-256 `checksums.txt` 供核对。完整说明见 [PRIVACY.md](../PRIVACY.md)。

欢迎提 Issue 和 PR，参见 [CONTRIBUTING.md](../../.github/CONTRIBUTING.md)。本项目采用 [MIT](../../LICENSE-MIT) 或 [Apache-2.0](../../LICENSE-APACHE) 双协议开源。

## 一点想法

童年时我只有一部酷派手机。没有网络的大把时间里，我会点开文件管理器，一个个研究里面的文件和它们的构成，却总被那些散落各处、又不知内容为何的文件弄得一头雾水。

大学时买了台威联通 NAS，才发现世界上有 Qsirch 这么好用的东西，可它只活在 NAS 里，没有 Windows 版。

screenpipe 珠玉在前，像是黑镜第一季第三集《The Entire History of You》里记忆颗粒的初级版本。它很未来，很后现代，几乎是人在本地搜索这件事上的终极形态，但对当下的世界来说太重了。

所以我做了 dowse。

科幻电影《她》像一则预言，不远的将来，AI 会接管我们的个人电脑。dowse 受此启发，也提供 MCP 接口供 AI 调用，只不过检索的是你自己的文件，在你自己的机器上。

如果你也有点强迫症、喜欢整理、对自己的文件系统有很强的掌控欲，那这个软件很适合你。性能和美感，是我同样在意的东西。

---

<p align="center">
  如果 dowse 帮你少翻了几次文件夹，欢迎在 GitHub 点个 ⭐，或到 <a href="https://github.com/ltspace/dowse/issues">Issues</a> 反馈。
</p>
