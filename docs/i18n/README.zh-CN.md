[English](../../README.md) | 简体中文 | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="../../crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>秒搜电脑里的文件内容 —— 不管是 PDF、Office 文档、代码还是截图。约 15 MB，全程离线，你和 AI 助手都能用。</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>下载 v1.5.1（约 15 MB）</strong></a> ·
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

### 桌面端（随时按 `Alt+\``）

1. 前往 **[GitHub Releases](https://github.com/ltspace/dowse/releases/latest)** 下载 `dowse_*_x64-setup.exe`（约 `15 MB`）。
2. 安装后随时按 **`Alt+\``** 呼出浮窗，一键勾选**桌面 / 文档 / 下载**或任意工作目录即可开始搜索。
3. 安装包**自动捆绑 `dowse` CLI 与 `dowse mcp` 并写入用户 `PATH`**，装完就能在终端或 AI 客户端里调用。

> [!NOTE]
> 安装包暂未做商业代码签名，首次运行若遇 Windows SmartScreen 提示，点**更多信息 → 仍要运行**即可（也可对照发布页 `checksums.txt` 核验 SHA-256）。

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

**通过 Cargo 安装最新 CLI（Rust 1.89+）：**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*（说明：`crates.io` 当前为 `v0.10.0`；如需最新功能请从 Git 或本地源码安装。）*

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

## 核心亮点

### 1. 截图和扫描版 PDF 里的字，不用联网也能直接搜

聊天报错截图文件名往往只剩一串日期，扫描出来的 PDF 文档里也没有现成文字。Dowse 调用 Windows 系统自带的本机识字能力在后台提取文字（扫描 PDF 自动识别前 25 页）——**不上传云端、不用额外下载几百 MB 的识别模型，也不需要 Copilot+ NPU**。

<p align="center">
  <img src="../screenshots/demo-ocr-pdf.zh-CN.gif" alt="dowse 实景演示：输入「报销 发票」秒搜微信报销驳回截图中的 OCR 文字，放大核对细节并下切至中文 PDF 财务制度">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../screenshots/ocr-preview.zh-CN.png" alt="dowse 图片 OCR 预览：1%–800% 缩放查看器与高亮 OCR 文本抽屉">
      <br><sub><b>1%–800% 放大看图与文字提取</b> — 密排小字放大核对，一键复制图中文字</sub>
    </td>
    <td width="50%" align="center">
      <img src="../screenshots/settings.zh-CN.png" alt="dowse 三栏设置面板（通用、索引与规则、AI / MCP）">
      <br><sub><b>三栏设置（<code>Ctrl+,</code>）</b> — 主题与 80%–150% 字号缩放、跳行编辑器、多文件夹与一键接入 AI</sub>
    </td>
  </tr>
</table>

### 2. 按 `Alt+\`` 毫秒搜出原文，一键跳到编辑器对应行

支持中文全拼/首字母搜文件名（`baoxiao`、`bxgf`）、中英分词与旧版 GBK 自动识别，高分屏下可按 `Ctrl+=` / `Ctrl+-` 独立调整界面字号（`80%`–`150%`）。长文档内多处命中可用 `Alt+↑/↓` 步进切换，标注精确 PDF `第 N 页` 或语法高亮 `第 N 行`，按 **`Ctrl+Shift+Enter`** 直接在**你自选的编辑器**中打开 `file:line`（支持 VS Code、Antigravity IDE、Cursor、Windsurf、Trae、Zed、Sublime Text、Notepad++、JetBrains 全家桶及任意自定义程序）。

担心把大代码仓加进来会卡顿或占空间？Dowse 默认遵守 **`.gitignore` / `.dowseignore`**，超大 CSV 和日志只读取**前 32 KB**，自动跳过网盘里未下载的在线占位文件，还自带 **4 套目录规则预设**与 `dowse inspect` 容量预估。

<p align="center">
  <img src="../screenshots/hero.zh-CN.png" alt="dowse 中文桌面浮窗，展示实时搜索结果、语法高亮预览、文内命中步进与行号跳转胶囊">
</p>

### 3. 一行命令接给 Claude Code / Codex / Antigravity，毫秒查本机资料

不用部署动辄上 GB 的本地向量库，也不用让 AI 助手在硬盘上漫无目的地扫文件。接入只读 `dowse mcp` 后，你的编码助手可以直接响应：

- *“帮我修一下刚刚截的那张报错图。”*（`3.25 ms` 按修改时间找最新截图，直接附带图中文字）
- *“找出我电脑里和限流有关的 PDF 方案和对应代码实现。”*（`<10 ms` 并发同义词检索，直接给出所在页码与代码行号）
- *“根据这周改过的文档帮我起草周报。”*（内置 `weekly-work-digest` Prompt）

**26 个真实项目、9,911 份文件实测（Windows）：**

| 搜索场景 | 不用 Dowse | 使用 Dowse | 速度提升 |
|---|---|---|---|
| **搜单个代码项目** | `25,932 ms` | **`5.8 ms`** *（一次搜全 26 仓）* | **4,500×** |
| **跨 25 个项目搜索** | `4,789 ms` | **`5.8 ms`** | **830×** |
| **搜 230 张截图里的字** | `14,713 ms` *（0 命中）* | **`4.6 ms`** | **3,170×** |
| **搜 PDF 里的正文** | `0 命中` | **`3.5 ms`** | **直接命中** |

[查看完整测试方法、Token 节省对比与原始数据 →](../BENCHMARKS.md)

**严格只读且自动避开敏感文件：** `read_file_chunk` 只读取已入库的内容，不会越权访问未添加的目录；建立索引时默认排除 `.env*`（保留 `.env.example`）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate` 与私钥（`*.pem`、`*.key`、`id_rsa`）。

---

## 和常见搜索工具的区别

| 核心能力 | dowse | Everything | Windows 自带搜索 | 本地向量 RAG / 裸 grep |
|---|---|---|---|---|
| **开源且零遥测** | ✅ `MIT / Apache-2.0` | ❌ 闭源免费软件 | ❌ 系统内置 | ✅ 视方案而定 |
| **文档与代码内容搜索** | ✅ 本地持久索引（`<15 ms`） | ⚠️ 1.4 按需 / 1.5α 内存 | ⚠️ 依赖 IFilter | ⚠️ 现扫慢或模型上 GB |
| **截图与扫描 PDF 识字** | ✅ 内置本机离线识别（无需另下模型） | ❌ 无原生 OCR | ❌ 几乎不可用 | ❌ 需额外搭 OCR 管线 |
| **全局浮窗与编辑器跳行** | ✅ `Alt+\`` + 自选编辑器跳行 | ⚠️ 仅文件名窗口 | ⚠️ `Win` 键面板 | ❌ 仅命令行 / API |
| **AI 接入与敏感文件隔离** | ✅ 只读 MCP + 自动排除 `.env*`/私钥 | ❌ 仅 `es` 命令行 | ❌ 无 | ❌ 易扫进密钥 / 吃显存 |
| **安装包与运行时体量** | ✅ **约 15 MB** | ✅ 极轻 | ✅ 系统自带 | ❌ 1 GB+ 权重与运行时 |

---

## 进阶参考（点击展开）

<details>
<summary><b>全部快捷键与搜索语法</b></summary>

| 快捷键 | 操作 |
|---|---|
| `Alt+\`` | 呼出 / 隐藏浮窗（可在设置中改键） |
| `Ctrl+Shift+Enter`（或点 `第 N 行` 胶囊） | 在设置的默认编辑器中直达 `file:line` |
| `Alt+↑` / `Alt+↓` | 在同一文件的多处命中（`1 / N`）之间跳转 |
| `↑` / `↓` / `Enter` | 上下选择（自动跨 50 条分页） / 默认程序打开 |
| `Ctrl+Enter` / `Ctrl+C` | 资源管理器定位 / 复制完整路径 |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | 筛选类型（`全部`/`文档`/`代码`/`图片`） / 排序 / 固定置顶 |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | 最大化 / 打开设置 / 快捷键速查 / 关闭或收起 |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 独立缩放界面字号（`80%`–`150%`，含小键盘） / 重置为 `100%` |

**查询语法（桌面端、CLI、MCP 共用）：**

| 语法 | 效果 | 示例 |
|---|---|---|
| 空格、`,` 或 `，` | 多词 AND（引号内逗号保持字面量） | `季度 预算`、`"dog", "cat"` |
| `"..."` | 精确短语匹配 | `"rate limiter"`、`"精确短语"` |
| `text:` / `content:` | 仅搜正文与图片 OCR 文字（排除纯文件名命中） | `text:deadline`、`content:"dark mode"` |
| `path:` / `ext:` | 路径词匹配 / 限定扩展名 | `path:reports ext:md` |
| `mtime:` / `size:` | 修改时间与文件体积筛选（`b`/`kb`/`mb`/`gb`） | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-词` / `NOT` | 大写 `OR` 或逻辑 / 排除关键词 | `a OR b`、`方案 -草稿` |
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

- **支持格式**：PDF（内嵌文本 + 纯图片扫描件前 25 页离线 OCR）、Office Open XML（`docx` / `xlsx` / `pptx`，带 32 MB/96 MB 防压缩炸弹上限）、Jupyter `.ipynb` 单元格（自动剔除 base64 图片噪音）、78 种代码/配置/着色器扩展名（`rs`、`py`、`ts`、`svelte`、`astro`、`tf`、`wgsl` 等）、无后缀 `Dockerfile` / `Makefile` / `Justfile`、`chardetng` 自动探测 UTF-8 BOM 与 **GBK**，以及 PNG/JPG/WebP/BMP 离线 OCR。
- **默认防护**：自动排除 `.git`、`node_modules`、`target`、`.venv`、`__pycache__`、`.gitignore` / `.dowseignore` 忽略项、`exclude_exts`、超限纯文本（默认仅索前 32 KB 头部）、云盘未下载占位文件及 `.env*` / 私钥凭据。

</details>

<details>
<summary><b>MCP 六大工具详解与性能实测</b></summary>

| 工具 | 用途 | 核心能力 |
|---|---|---|
| `multi_search` | RRF 并行同义词融合 | `<10 ms` 融合 1–10 组查询（`k=60`），支持 `ext`、`exclude_ext`、`path_prefix`、`exclude_path`、`first_line`/`first_page` |
| `recent_files` | 零关键词时间线 | 按 `"30m"`/`"24h"`/`"7d"` 查近期变更，支持 `kind="image"`/`"text"`、内联 OCR/正文摘要 |
| `search` | 确定性 BM25 检索 | 全语法 + 严格目录边界 `path_prefix`、`exclude_path`、`ext`/`exclude_ext`、排序与 `first_line`/`first_page` 锚点 |
| `preview` | 多窗口锚点定位 | 返回文内所有 `«»` 高亮窗口及精确 `page`、`line`、Unicode `char_offset` |
| `read_file_chunk` | 快照锚点跳读 | `offset_chars` + `max_chars`（`1..=8000`），仅读已索引快照，省约 90% 上下文 Token |
| `index_status` | 索引与规则诊断 | 文档总数、已注册根目录、磁盘占用与生效中的排除及密钥防火墙规则 |

设置页 `Ctrl+, → AI / MCP` 附带 3 个开箱即用 Prompt：`inspect-latest-screenshot`、`weekly-work-digest`、`deep-doc-research`。

| 指标 | 实测结果 | 测试说明 |
|---|---|---|
| **Windows 安装包（`v1.5.1`）** | **约 15 MB**（`0 B` 捆绑模型） | NSIS 安装包（桌面浮窗 + CLI/MCP sidecar） |
| **热索引交互与 MCP 延迟** | **词法 `<15 ms`** · **RRF 融合 `<10 ms`** | 本机 Tantivy 快照（`RRF, k=60`） |
| **CLI 纯文本构建（1 万文件 / 437.7 MB）** | **10.0–10.6 s** | `v0.7.0` CLI 基准（i7-13700K / 64 GB 内存） |
| **CLI 文本 + OCR（1.51 万文件，含 5,100 图）** | **~46.6 s**（单遍，峰值 **~327 MB** 内存） | schema `v6` 与分代重建前基准，供量级参考 |

</details>

<details>
<summary><b>架构设计、设计文档与路线图</b></summary>

- **双 crate 架构**：`dowse`（Tantivy BM25 + RRF 核心、`jieba`/拼音、`chardetng`、抽取器、密钥防火墙、WinRT OCR、CLI 与 MCP）+ `dowse-app`（Tauri 2 + Svelte 5 桌面浮窗，严格通过库 API 调用核心层）。
- **两级索引更新**：运行期文件监听（`500 ms` 防抖合批）+ 启动对账，具备管理员权限的 NTFS 卷透明升级 MFT / USN Journal；全量重建采用分代原子切换（`active_generation`），换盘支持 `复制 → 校验 → 切换`。
- **设计文档（中文）**：[M2 — 浮窗](../DESIGN-M2-浮窗.md) · [M3 — 增量索引](../DESIGN-M3-增量索引.md) · [M4 — OCR 管线](../DESIGN-M4-OCR管线.md) · [M5 — MCP 服务器](../DESIGN-M5-MCP.md) · [M6 — NTFS 快速层](../DESIGN-M6-NTFS快速层.md) · [M7 — 多根索引](../DESIGN-M7-多根索引.md)
- **路线图**：M1–M8 与工作区防污染、规则预设、`inspect`、单根策略、自选编辑器跳行与多目录体验打磨已于 `v1.5.1` 发布 · 语义向量混合检索（探索中）。

</details>

---

## 隐私与开源协议

所有索引与配置均严格保存在本机（默认为 `%LOCALAPPDATA%\dowse\data`，可在设置中换盘迁移），零网络请求、零遥测，每次发布均附带 SHA-256 `checksums.txt`。完整条款见 [PRIVACY.md](../PRIVACY.md)。

欢迎提 Issue 与 PR（详见 [CONTRIBUTING.md](../../.github/CONTRIBUTING.md)）。本项目采用 [MIT](../../LICENSE-MIT) 或 [Apache-2.0](../../LICENSE-APACHE) 双重开源协议。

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
