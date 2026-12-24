English | [简体中文](docs/i18n/README.zh-CN.md) | [日本語](docs/i18n/README.ja.md) | [한국어](docs/i18n/README.ko.md) | [Español](docs/i18n/README.es.md) | [Italiano](docs/i18n/README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Instantly search inside your files — PDFs, Office docs, code, and screenshots — in ~15 MB, 100% offline, for you and your AI agents.</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Download v1.5.2 (~15 MB)</strong></a> ·
  <a href="https://lter.space/dowse/en/">Website</a> ·
  <a href="https://lter.space/dowse/en/guide/">User Guide</a> ·
  <a href="#30-second-quick-start">MCP Setup</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="Latest release"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="Downloads"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub stars"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI status"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="License"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="Platform: Windows">
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP server score"></a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="Dowse live demo: instant as-you-type search, syntax-colored code preview, image OCR zoom viewer, and settings">
</p>

---

## 30-Second Quick Start

### Desktop App (`Alt+\`` anywhere)

1. Download `dowse_*_x64-setup.exe` (`~15 MB`) from the **[Latest Release](https://github.com/ltspace/dowse/releases/latest)**.
2. Run it and press **`Alt+\``** to summon the overlay — pick **Desktop / Documents / Downloads** in one click (or choose any work folder).
3. The installer **bundles the `dowse` CLI & `dowse mcp` server into your user `PATH` automatically**.

> [!NOTE]
> The installer is currently unsigned; if Windows SmartScreen prompts on first run, click **More info → Run anyway** (or verify SHA-256 via `checksums.txt`).

### Connect Your AI Agent (`dowse mcp`)

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

<details>
<summary><b>Antigravity / Claude Desktop JSON · Cargo install · Build from source</b></summary>

**Antigravity / Claude Desktop (`mcpServers` JSON):**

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

**Install CLI via Cargo (Rust 1.89+):**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Note: `crates.io` currently hosts `v0.10.0`; install from Git or a local checkout for `v1.5.2`+ features.)*

**Build desktop + CLI from source (Rust 1.89+ & Node.js LTS):**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## Why Dowse

### 1. Search Text Inside Screenshots & Scanned PDFs — Offline, in ~15 MB

Chat error screenshots saved as `Screenshot (42).png` and scanned PDFs with no selectable text are invisible to filename launchers. Dowse uses Windows' built-in text recognition locally in the background (up to 25 pages per scanned PDF) — **no extra AI model downloads, no Copilot+ NPU required, and zero cloud uploads**.

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="Dowse demo: find an error code inside a Slack screenshot via offline OCR and jump straight to the matching PDF policy">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="Dowse image OCR preview with 1%-800% zoom viewer and highlighted OCR text drawer">
      <br><sub><b>1%–800% Zoom Viewer &amp; Text Panel</b> — inspect tiny text and copy matched lines</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Dowse 3-tab Settings panel with General, Index & Rules, and AI / MCP">
      <br><sub><b>3-Tab Settings (`Ctrl+,`)</b> — themes, 80%–150% UI zoom, line-jump editor, multi-folder &amp; 1-click MCP</sub>
    </td>
  </tr>
</table>

### 2. Press `Alt+\`` for Instant Previews, Then Jump Straight to the Matched Line

Type Chinese pinyin (`baoxiao`, `bxgf`), CJK, legacy GBK, or English code symbols. Step across multiple hits inside long files (`Alt+↑/↓`) with exact `Page N` / syntax-highlighted `Line N` badges, scale the UI independently (`Ctrl+=` / `Ctrl+-`, `80%–150%`), and press **`Ctrl+Shift+Enter`** to jump straight to `file:line` in **your chosen editor** — VS Code, Antigravity IDE, Cursor, Windsurf, Trae, Zed, Sublime Text, Notepad++, JetBrains IDEs, or any custom app.

Worried about giant code workspaces? Dowse honors **`.gitignore` / `.dowseignore`**, caps noisy logs/CSVs at a **32 KB head-only prefix**, skips cloud-only placeholders (OneDrive / iCloud / Synology), and ships with **4 built-in & shareable JSON rule presets** plus `dowse inspect` dry-runs.

<p align="center">
  <img src="docs/screenshots/hero.png" alt="Dowse desktop overlay showing live search results, syntax-highlighted preview, match stepper, and editor line-jump pill">
</p>

### 3. Instant Local Search for AI Agents — Without 1 GB Models or Secret Leaks

Stop burning context tokens with blind filesystem greps or heavy 1 GB local vector stacks. `dowse mcp` serves your local index over `stdio` so agents can handle prompts like:

- *"Fix the error in the screenshot I just saved."* (`3.25 ms` recent-file lookup with extracted screenshot text)
- *"Find the rate-limiter PDF spec and matching implementation in this workspace."* (`<10 ms` parallel synonym search with exact page & line locations)
- *"Draft my weekly update from docs I edited this week."* (built-in `weekly-work-digest` prompt)

**Measured on 26 real projects (9,911 files) on Windows:**

| Task | Without Dowse | With Dowse | Speedup |
|---|---|---|---|
| **Search one code project** | `25,932 ms` | **`5.8 ms`** *(all 26 projects)* | **4,500×** |
| **Search across 25 projects** | `4,789 ms` | **`5.8 ms`** | **830×** |
| **Search 230 screenshots** | `14,713 ms` *(0 hits)* | **`4.6 ms`** | **3,170×** |
| **Search inside PDFs** | `0 hits` | **`3.5 ms`** | **Direct hit** |

[Full benchmark methodology, token breakdown & raw numbers →](docs/BENCHMARKS.md)

**Strictly read-only & safe around secrets:** `read_file_chunk` only reads indexed text (never arbitrary paths on disk), and indexing automatically excludes `.env*` (allowing `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, and private keys (`*.pem`, `*.key`, `id_rsa`).

---

## At-a-Glance Comparison

| Capability | dowse | Everything | Windows Search | Local Vector RAG / raw grep |
|---|---|---|---|---|
| **Open source & zero telemetry** | ✅ `MIT / Apache-2.0` | ❌ Closed freeware | ❌ OS built-in | ✅ Varies |
| **Persistent document content search** | ✅ Local on-disk index (`<15 ms`) | ⚠️ 1.4 on-demand / 1.5α RAM | ⚠️ Depends on IFilters | ⚠️ Slow on-demand or GB weights |
| **Screenshot & scanned PDF text** | ✅ Built-in offline recognition | ❌ No native OCR | ⚠️ OS dependent | ❌ Requires extra OCR stack |
| **Hotkey overlay & editor line-jump** | ✅ `Alt+\`` + configurable editor | ⚠️ Filenames only | ⚠️ `Win` key UI | ❌ CLI / API only |
| **AI MCP & secret exclusion** | ✅ Read-only MCP + `.env*`/key guard | ❌ `es` CLI only | ❌ None | ❌ Greps secrets / heavy GPU |
| **Footprint** | ✅ **~15 MB** installer | ✅ Tiny | ✅ OS built-in | ❌ 1 GB+ models & runtime |

---

## Reference (Expand as Needed)

<details>
<summary><b>Keyboard Shortcuts &amp; Search Syntax</b></summary>

| Shortcut | Action |
|---|---|
| `Alt+\`` | Summon / hide overlay (rebindable in Settings) |
| `Ctrl+Shift+Enter` (or click `Line N`) | Open file at `file:line` in your configured editor |
| `Alt+↑` / `Alt+↓` | Step between multiple matches (`1 / N`) inside a file |
| `↑` / `↓` / `Enter` | Select result (crosses 50-item pages) / Open with default app |
| `Ctrl+Enter` / `Ctrl+C` | Reveal in File Explorer / Copy full path |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | Type filter (`All`/`Docs`/`Code`/`Images`) / Sort / Pin window |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | Maximize / Settings / Shortcut sheet / Close or hide |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom UI size (`80%`–`150%`, numpad supported) / Reset to `100%` |

**Query syntax (shared across overlay, CLI, and MCP):**

| Syntax | Meaning | Example |
|---|---|---|
| Space, `,`, or `，` | Multi-term AND (commas in quotes stay literal) | `quarterly budget`, `"dog", "cat"` |
| `"..."` | Exact phrase match | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Match body & OCR text only (skip filename-only hits) | `text:deadline`, `content:"dark mode"` |
| `path:` / `ext:` | Match path tokens / filter by extension | `path:reports ext:md` |
| `mtime:` / `size:` | Filter by modified date or size (`b`/`kb`/`mb`/`gb`) | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-term` / `NOT` | Uppercase `OR` disjunction; exclude terms | `a OR b`, `proposal -draft` |
| Chinese pinyin | Match Chinese filenames by full pinyin or initials | `bxgf`, `baoxiao`, `yinhang` |

</details>

<details>
<summary><b>CLI Quick Reference, Workspace Presets &amp; Supported Formats</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # dry-run size & noise estimate before indexing
dowse add E:\projects --gitignore true --ocr false  # add a root incrementally with per-root overrides
dowse index D:\docs                                 # full crash-safe generational rebuild + OCR
dowse roots list                                    # inspect or toggle per-root .gitignore / OCR policies
dowse rules preset list                             # code-workspace / docs-archive / hybrid / minimal-clean
dowse rules preset apply code-workspace             # apply preset, or export/import shareable JSON files
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse search 'text:限流 ext:md,rs'                   # query from terminal
dowse status                                        # show index location, doc count, roots, and rules
dowse watch                                         # foreground file watcher + background OCR
dowse mcp                                           # start read-only stdio MCP server
```

- **Formats**: PDF (text layers + 25-page scanned OCR fallback), Office Open XML (`docx`/`xlsx`/`pptx` with 32 MB/96 MB zip-bomb caps), Jupyter `.ipynb` cells (skipping base64 images), 78 code/config/shader formats (`rs`, `py`, `ts`, `svelte`, `astro`, `tf`, `wgsl`, etc.), extensionless `Dockerfile`/`Makefile`/`Justfile`, UTF-8 BOM & GBK auto-detection (`chardetng`), and PNG/JPG/WebP/BMP offline OCR.
- **Built-in protection**: Skips `.git`, `node_modules`, `target`, `.venv`, `__pycache__`, `.gitignore`/`.dowseignore` matches, `exclude_exts`, oversized text over cap (default 32 KB prefix), dehydrated cloud placeholders, and `.env*`/private key secrets.

</details>

<details>
<summary><b>MCP Tools, Built-in Prompts &amp; Benchmarks</b></summary>

| Tool | Purpose | Key capabilities |
|---|---|---|
| `multi_search` | Parallel synonym search | 1–10 queries fused via RRF (`k=60`) in `<10 ms`; `ext`, `exclude_ext`, `path_prefix`, `exclude_path`, `first_line`/`first_page` |
| `recent_files` | Zero-keyword timeline | `"30m"`/`"24h"`/`"7d"`, `kind="image"`/`"text"`, `ext`, `path_prefix`, inline OCR/text excerpts |
| `search` | Deterministic BM25 | Full query syntax + `path_prefix`, `exclude_path`, `ext`/`exclude_ext`, sorting, `first_line`/`first_page` |
| `preview` | Hit window anchors | Highlighted `«»` windows with PDF `page`, code `line`, and Unicode `char_offset` |
| `read_file_chunk` | Snapshot reader | `offset_chars` + `max_chars` (`1..=8000`) from indexed snapshots only |
| `index_status` | Index diagnostics | Document count, registered `roots`, disk usage, and active firewall/exclusion rules |

Built-in MCP prompts (`AI / MCP` tab in `Ctrl+,` Settings): `inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`.

| Metric | Measured Result | Notes |
|---|---|---|
| **Windows installer (`v1.5.2`)** | **~15 MB** (`0 B` bundled models) | NSIS installer (desktop app + CLI/MCP sidecar) |
| **Warm query latency** | **`<15 ms`** search · **`<10 ms`** RRF | Local Tantivy snapshot (`k=60`) |
| **CLI text build (10k files / 437.7 MB)** | **10.0–10.6 s** | `v0.7.0` CLI baseline (i7-13700K, 64 GB RAM) |
| **CLI text + OCR (15.1k files, 5.1k PNGs)** | **~46.6 s** (single pass, **~327 MB** RAM) | Pre-schema `v6` / pre-generational `v0.7.0` baseline |

</details>

<details>
<summary><b>Architecture, Design Docs &amp; Roadmap</b></summary>

- **Two crates**: `dowse` (Tantivy BM25 + RRF core, `jieba`/pinyin, `chardetng`, extractors, Secret Firewall, WinRT OCR, CLI & MCP) and `dowse-app` (Tauri 2 + Svelte 5 desktop overlay depending strictly on the library core).
- **Two-tier sync**: Live file-watching (`500 ms` debounce) + startup reconciliation, transparently upgrading to NTFS MFT / USN Journal under admin rights; generational atomic rebuilds (`active_generation`) and safe `copy → verify → switch` storage migration.
- **Design docs (Chinese)**: [M2 — Overlay](docs/DESIGN-M2-浮窗.md) · [M3 — Incremental Indexing](docs/DESIGN-M3-增量索引.md) · [M4 — OCR Pipeline](docs/DESIGN-M4-OCR管线.md) · [M5 — MCP Server](docs/DESIGN-M5-MCP.md) · [M6 — NTFS Fast Path](docs/DESIGN-M6-NTFS快速层.md) · [M7 — Multi-Root Indexing](docs/DESIGN-M7-多根索引.md)
- **Roadmap**: M1–M8 + workspace hygiene, presets, `inspect`, per-root overrides, configurable editor line-jump & UI polish (`v1.5.2`) · Semantic search / hybrid ranking (exploring).

</details>

---

## Privacy, Contributing & License

Your index and config stay strictly on your machine (`%LOCALAPPDATA%\dowse\data` by default, movable in Settings). Zero network requests, zero telemetry, verifiable SHA-256 `checksums.txt` on every release. See [PRIVACY.md](docs/PRIVACY.md).

Contributions and feedback are welcome — see [CONTRIBUTING.md](.github/CONTRIBUTING.md). Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

## A note

As a kid I had a single Coolpad phone. In the long stretches without internet, I would open
the file manager and study the files one by one, trying to figure out what they were and how
they fit together, forever lost among files scattered everywhere with no idea what any of
them held.

In college I bought a QNAP NAS and discovered Qsirch, a genuinely good thing, except it lived
only on the NAS and had no Windows version.

screenpipe got there first, a kind of primitive version of the memory grain from Black Mirror
S1E3, The Entire History of You. Very future, very post-modern, close to the ultimate form of
local search, but far too heavy for the world as it is now.

So I made dowse.

The film Her reads like a prophecy: before long, AI will run our personal computers. dowse
takes its cue from that and exposes an MCP interface for AI to call, except what it searches
is your own files, on your own machine.

If you are a little obsessive, if you like keeping things in order, if you want real control
over your own file system, this is for you. Performance and beauty are things I cared about
just as much.

---

<p align="center">
  If dowse helps you find what matters faster, consider giving it a ⭐ on GitHub or <a href="https://github.com/ltspace/dowse/issues">sharing feedback</a>.
</p>
