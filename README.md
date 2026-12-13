English | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Local full-text, scanned PDF &amp; screenshot OCR search for Windows — ~15 MB, 100% offline, one hotkey away.</strong><br>
  Search filenames (including Chinese pinyin), PDFs, Office docs, 75+ code formats, and screenshot text in milliseconds—jump straight to matched editor lines, or give AI coding agents local multimodal memory via <code>dowse mcp</code>.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Download v1.4.0</strong></a> ·
  <a href="https://lter.space/dowse/en/">Website</a> ·
  <a href="https://lter.space/dowse/en/guide/">User Guide</a> ·
  <a href="#mcp-server-for-ai-agents">MCP Setup</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="Latest release"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="Downloads"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub stars"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI status"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="License"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="Platform: Windows">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.89%2B%20(2024)-orange?logo=rust&logoColor=white" alt="Rust 1.89+ (2024 edition)"></a>
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP server score"></a>
</p>

<p align="center">
  <a href="#why-dowse">Why dowse</a> ·
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#search-syntax">Search Syntax</a> ·
  <a href="#mcp-server-for-ai-agents">MCP for AI</a> ·
  <a href="#performance--footprint">Benchmarks</a> ·
  <a href="#architecture">Architecture</a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="Dowse live demo searching the opencode codebase: instant as-you-type search, TypeScript code preview, image OCR preview and zoom viewer, and settings">
</p>

---

## Why dowse

Most Windows users end up juggling two incomplete halves: filename launchers that cannot search inside documents without slow on-demand scans, or heavy background tools that choke on mixed Chinese/English text and cannot read screenshots.

`dowse` (named after a dowsing rod) is built around three goals in one native Windows binary:

1. **Persistent full-content index** — Keep filenames (with CJK pinyin recall), PDFs, Office docs, Jupyter notebooks, 75+ code/config formats, and OCR text pre-indexed locally in Tantivy so queries return in `<15 ms`.
2. **Offline screenshot & scanned-PDF OCR on ordinary PCs** — Recognize text inside PNG/JPG/WebP/BMP images and textless scanned PDFs (up to 25 pages/file) locally via `Windows.Data.Pdf` + `Windows.Media.Ocr` — zero bundled model bloat, zero cloud uploads, no Copilot+ NPU required.
3. **One local index for humans and coding agents** — Summon the dual-theme overlay with `Alt+\``, jump straight to `file:line` in Cursor / VS Code (`Ctrl+Shift+Enter`), or connect Claude Code / Cursor / Claude Desktop / Codex via the upgraded `dowse mcp` server (`multi_search` RRF synonym fusion, `recent_files` timeline, anchor jump reading, and Secret Firewall).

| Capability | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows Search | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| Open source & zero telemetry | ✓ (`MIT / Apache-2.0`) | ✗ (closed-source freeware) | ✗ (closed-source; analytics noted in GUI) | ✗ (OS built-in) | ✓ (EPL / GPL) |
| File name, pinyin & instant search | ✓ (incl. Chinese full pinyin & initials) | ✓ (fastest MFT filename index) | ✓ | ✓ | ✓ |
| Persistent document full-text | ✓ (on-disk Tantivy BM25: PDF, Office, `.ipynb`, 75+ code exts) | 1.4: on-demand · 1.5α: opt-in in-RAM (~1 GB scope recommended) | ✓ (broad formats) | depends on indexed folders & IFilters | ✓ (Java / C+SQLite or ES) |
| Offline screenshot & scanned PDF OCR | ✓ (`Windows.Data.Pdf` + `Windows.Media.Ocr`, 0 B model bloat) | ✗ (no native OCR) | separate OCR build | OS / version dependent | DocFetcher: ✗ · sist2: optional Tesseract |
| Chinese segmentation & GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (literal / substring) | ✓ | limited | DocFetcher: limited · sist2: trigrams |
| Global overlay & editor line-jump | ✓ (`Alt+\`` + `Page`/`Line` stepper + Cursor/VS Code jump) | ✓ (filename window) | ✗ (standard window) | ✓ (`Win` key) | ✗ (Java window / Web UI) |
| Built-in AI MCP server + CLI | ✓ (`dowse mcp`: RRF `multi_search`, `recent_files`, Secret Firewall + CLI) | CLI (`es`), no built-in MCP | ✗ | ✗ | sist2: CLI/Web, no MCP |
| Cloud & secret protection | ✓ (skips cloud placeholders + blocks `.env*` & private keys) | metadata-only safe | depends on config | OS-managed | ✗ (may hydrate cloud files) |
| Windows footprint | ✓ (Rust + Tauri 2, `~15 MB`) | ✓ (tiny C/C++) | larger with OCR pack | OS built-in | Java VM / Linux-first (Web UI or Docker) |

**How dowse fits alongside other tools:**

- **Complements launchers (`Listary`, `Flow Launcher`, `Raycast for Windows`)**: Launchers excel at app launching, clipboard history, and plugins, while `dowse` maintains the persistent disk full-text, scanned-PDF, and screenshot OCR index they don't — complete with in-file match stepping (`Alt+↑/↓`) and `Ctrl+Shift+Enter` jumps to Cursor / VS Code.
- **Faster & leaner than 1 GB local vector RAG or raw `filesystem` MCPs (`ripgrep-all`, Python/Ollama RAG)**: `rga` re-scans PDFs on demand, raw `filesystem` MCPs grep blindly without OCR or secret filtering, and vector stacks demand GB-scale embedding weights and GPU/RAM overhead. `dowse` pairs RRF parallel synonym fusion (`multi_search`, `<10 ms`), zero-keyword timelines (`recent_files`), and `char_offset` anchor reading inside one `~15 MB` native binary.

---

## Features

| | |
|---|---|
| 🔍 **Instant typeahead & filename pinyin** | Prefix and CJK character recall, BM25 ranking, plus Chinese filename full-pinyin & initials matching (`baoxiao`, `bxgf`, common heteronyms like `yinhang` / `xingdong`) with zero body-index bloat |
| 📄 **Broad docs, notebooks & 75+ code formats** | PDF, DOCX/XLSX/PPTX (with 32 MB/96 MB zip-bomb memory caps), `.ipynb` Jupyter cells (skipping base64 image noise), 75+ modern code/shader/config extensions (`.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl`, etc.), and extensionless `Dockerfile` / `Makefile` / `Justfile` |
| 🖼️ **Offline screenshot & scanned PDF OCR** | Recognizes PNG/JPG/WebP/BMP images and textless **scanned PDFs** (stamped contracts, invoices, notices, up to 25 pages/file) locally via `Windows.Data.Pdf` + `Windows.Media.Ocr` — 0 bytes of bundled model bloat, plus a 1%–800% zoom/pan viewer and highlighted OCR drawer |
| 🎯 **In-file match stepper & editor line-jump** | Step across hits inside long files (`1 / N` or `Alt+↑/↓`), see exact PDF `Page 14` or syntax-colored code `Line 86` badges, and press `Ctrl+Shift+Enter` (or click the line pill) to open **Cursor / VS Code** straight at `file:line` |
| 🪟 **Launcher craft, multi-root & dual themes** | 1-click `Desktop / Documents / Downloads` cold-start quick-pick, full multi-folder manager in 3-tab `Ctrl+,` Settings, remembered window position & resident pin state, and live `Framed Sheet` (light) / `Smoked Mica` (dark) themes |
| 🛡️ **Secret firewall, cloud safety & atomic rebuilds** | Index-time Secret Firewall excludes `.env*` (allowing `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, and private keys (`*.pem`, `*.key`, `id_rsa`); skips dehydrated OneDrive/iCloud/Synology placeholders; crash-safe generational rebuilds and `copy → verify → switch` storage migration |
| 🤖 **Multimodal memory & timeline MCP** | Read-only `stdio` MCP server featuring `multi_search` (RRF `k=60`), `recent_files` timeline (`"30m"`/`"24h"`/`"7d"`), anchor-jump `preview` + `read_file_chunk`, 3 built-in prompts, and 1-click setup for Claude Code, Cursor, Claude Desktop & Codex |
| 🔒 **Local-first & zero telemetry** | Index lives strictly on your own disk; zero network requests, zero background telemetry, reproducible SHA-256 `checksums.txt` |

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="Dowse demo searching an error code inside a Slack screenshot via offline OCR, zooming the image, and jumping to the matching PDF policy">
  <br><sub><b>Everyday Screenshot OCR + PDF Search</b> — Find <code>ERR_TAX_403</code> inside a Slack screenshot, inspect highlighted OCR text, and jump straight to the PDF policy</sub>
</p>

<p align="center">
  <img src="docs/screenshots/hero.png" alt="Dowse desktop overlay showing live search results and syntax-highlighted preview">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="Dowse image OCR preview with Enlarge image button and highlighted OCR text drawer">
      <br><sub><b>Image Preview &amp; OCR Drawer</b> — Enlarge to 1%–800% zoom/pan viewer and highlight matched OCR terms</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Dowse 3-tab Settings panel with General, Index & Rules multi-folder manager, and 1-click AI / MCP setup">
      <br><sub><b>3-Tab Settings, Multi-Root &amp; 1-Click MCP</b> — Switch live between Framed Sheet &amp; Smoked Mica themes, manage multiple folders, migrate storage, and copy MCP configs</sub>
    </td>
  </tr>
</table>

---

## Quick Start

### 1. Windows Installer (Recommended)

Download `dowse_*_x64-setup.exe` (`~15 MB` for `v1.4.0`, verified by `checksums.txt`) from the [latest GitHub Release](https://github.com/ltspace/dowse/releases/latest), run it, and press `Alt+\`` to summon the overlay (with 1-click `Desktop / Documents / Downloads` quick-pick on first launch).

The installer also **bundles the `dowse` CLI sidecar and adds it to your user `PATH` automatically**, so `dowse` and `dowse mcp` work from any terminal right after installation.

> [!NOTE]
> The installer is currently unsigned, so Windows SmartScreen may show a warning on first launch. Click **More info** → **Run anyway** to proceed, or verify the file against the `checksums.txt` SHA-256 published with each release.

### 2. CLI via Cargo (Rust 1.89+)

Install the latest `v1.4.0` CLI directly from Git:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Note: `crates.io` currently hosts `dowse` `v0.10.0`; install from Git or a local checkout for `v1.4.0` features.)*

### 3. CLI Quick Reference

```powershell
dowse index D:\docs                 # full crash-safe generational index + OCR
dowse add E:\projects               # add another root incrementally without full rebuild
dowse search 限流                    # full-text search
dowse search '"精确短语"'            # exact phrase query
dowse status                        # show index path, doc count, roots, and active rules
dowse rules show                    # view excluded dirs, extra extensions, size cap, skip-cloud
dowse rules set --skip-cloud true   # skip dehydrated cloud-only placeholders (default: true)
dowse watch                         # foreground watcher + background OCR pipeline
dowse mcp                           # start read-only MCP server over stdio
```

<details>
<summary><b>Build from source (requires Rust 1.89+ and Node.js LTS)</b></summary>

The Tauri desktop app bundles the `dowse` CLI as an external sidecar (`crates/dowse-app/src-tauri/binaries/dowse-x86_64-pc-windows-msvc.exe`), so build and copy the CLI binary before `cargo tauri build`:

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# 1. Build the CLI sidecar and place it where Tauri expects externalBin
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe

# 2. Build the Tauri 2 + Svelte 5 overlay installer
cd crates\dowse-app
npm install
npx tauri build
```

The NSIS installer is emitted under `target\release\bundle\nsis\`.

</details>

---

## Search Syntax

The same query engine powers the desktop overlay, CLI, and MCP server:

| Syntax | Behavior | Example |
|---|---|---|
| Space, `,`, or `，` | Multi-term AND (commas inside quotes stay literal) | `quarterly budget`, `"dog", "cat"` |
| `"..."` | Exact phrase match | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Match body & image OCR text only (excludes filename-only hits) | `text:deadline`, `content:"dark mode"` |
| `path:` | Tokenized path match (filename or parent folders) | `path:reports`, `path:"my docs"` |
| `mtime:` | Modified date filter (`>`, `>=`, `<`, `<=`; `YYYY-MM-DD` or `YYYY-MM` UTC) | `mtime:>2026-01-01`, `mtime:<=2026-07` |
| `size:` | File size filter (`>`, `>=`, `<`, `<=`; `b`, `kb`, `mb`, `gb`) | `size:>10mb`, `size:<500kb` |
| `OR` / `-term` / `NOT` | Uppercase `OR` disjunction; `-term` or uppercase `NOT term` to exclude | `path:a foo OR path:b bar`, `proposal -draft` |
| `ext:` | Filter by a single file extension | `deployment ext:md` |
| Chinese pinyin / initials | Match Chinese filenames by full pinyin or initials (incl. common heteronyms) | `bxgf`, `baoxiao`, `yinhang` |

## Overlay Controls & Shortcuts

The overlay remembers custom window position (resettable in Settings), per-monitor clamped size, resident pin state, resizable split-pane ratio, and last 10 local searches. Results paginate in groups of 50 (`‹ 1 / N ›`), previews show exact PDF `Page N` or syntax-colored code `Line N` pills, and right-clicking any row opens an Explorer-style context menu.

| Shortcut | Action |
|---|---|
| `Alt+\`` | Summon / hide overlay (rebindable in Settings) |
| `F11` (or maximize button / double-click title bar) | Maximize / restore window |
| `↑` / `↓` | Select result (crosses 50-item page boundaries at top/bottom) |
| `Alt+↑` / `Alt+↓` | Step across multiple matches (`1 / N`) inside the active document or source file |
| `Enter` | Open file (or reuse highlighted recent search) |
| `Ctrl+Shift+Enter` (or click `Line N` pill) | Open matched code/config file straight at `file:line` in **Cursor** or **VS Code** |
| `Ctrl+Enter` | Reveal file in Explorer |
| `Ctrl+C` | Copy full file path |
| `Delete` | Remove selected entry from Recent Searches |
| `Ctrl+P` / `Ctrl+S` | Cycle file-type filter (`All` / `Docs` / `Code` / `Images`) / Sort order |
| `Ctrl+D` | Pin / unpin window on top |
| `Ctrl+,` / `Ctrl+/` | Open 3-tab Settings (`General` / `Index & Rules` / `AI / MCP`) / Shortcut cheat sheet |
| `Esc` | Close image zoom viewer / modal / menu, or hide overlay |

---

## MCP Server for AI Agents

`dowse mcp` turns your local Tantivy index into **multimodal memory and a recent-work timeline** for coding agents over `stdio` — strictly read-only, reloading the active generation on every call, and following live `storage_dir` migrations (`config.json` or `DOWSE_INDEX_DIR`) with zero write contention alongside the desktop app or `dowse watch`.

**Why `dowse mcp` beats 1 GB local vector RAG & raw `filesystem` MCPs:**

- **`multi_search` (RRF Parallel Synonym Fusion)**: The LLM expands 3–8 bilingual/synonym angles in a single call; Dowse runs them in `<10 ms` and fuses rankings via Reciprocal Rank Fusion (`RRF, k=60`) across Office docs, scanned PDFs, screenshots, notebooks, and code — with **0 bytes of embedding models and 0 GPU RAM**.
- **Anchor Jump Reading (`preview` → `page` / `line` / `char_offset` → `read_file_chunk`)**: `preview` returns all matched windows with exact PDF `page`, code `line`, and Unicode `char_offset` so agents jump straight to Page 94 of a PDF via `read_file_chunk(offset_chars=...)`, cutting ~90% of wasted context tokens.
- **`recent_files` Zero-Keyword Timeline**: Query files modified in `"30m"`, `"24h"`, or `"7d"` (filtered by `kind="image"`, `ext`, or `path_prefix`) with inline OCR/text excerpts — letting an agent answer *"fix the error in the screenshot I just saved"* or *"draft my weekly report from docs and sheets I edited this week"*.
- **Secret Firewall & Built-in MCP Prompts**: Hard index-time blocklist keeps `.env*` (allowing `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, and private keys (`*.pem`, `*.key`, `id_rsa`) out of the index, and `read_file_chunk` never opens arbitrary unindexed disk paths. Ships with **3 ready-to-run MCP prompts** (`inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`) and **1-click copy setup** inside `Ctrl+, → AI / MCP`.

**Claude Code & Codex (one-liners):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

**Cursor / Claude Desktop / generic MCP client (`mcpServers` JSON):**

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

| Tool | Purpose | Key capabilities |
|---|---|---|
| `multi_search` | Parallel RRF synonym fusion | 3–8 query angles fused via `RRF (k=60)` in `<10 ms`, optional `ext`, `path_prefix`, `limit` |
| `recent_files` | Zero-keyword work timeline | `since` (`"30m"`, `"24h"`, `"7d"`, etc.), `kind` (`"image"` / `"doc"` / `"code"`), `ext`, `path_prefix`, inline OCR/text excerpts |
| `search` | Deterministic BM25 search | `query`, `path_prefix` (exact folder boundary), multi-`ext`, `sort` (`relevance` / `mtime` / `size`), `limit` / `offset`, `total_hits` |
| `preview` | Anchor-aware hit windows | Highlighted `«»` match windows with exact `page`, `line`, Unicode `char_offset`, byte `size`, `mtime_unix_ms`, `kind` |
| `read_file_chunk` | Snapshot anchor reading | `offset_chars` + `max_chars` (`1..=8000`) read strictly from the indexed snapshot — never opens arbitrary disk paths |
| `index_status` | Index & firewall diagnostics | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, active exclusion & firewall rules |

---

## Supported Formats & Chinese Text Handling

- **Plain text, configs, shaders & source code (75+ built-in extensions + extensionless dev files + `extra_text_exts`)**:
  - Built-in extensions (78): `txt`, `md`, `markdown`, `rst`, `adoc`, `tex`, `org`, `log`, `csv`, `tsv`, `json`, `toml`, `yaml`, `yml`, `ini`, `cfg`, `conf`, `properties`, `xml`, `html`, `htm`, `css`, `scss`, `sass`, `less`, `sql`, `graphql`, `gql`, `proto`, `tf`, `tfvars`, `hcl`, `nix`, `cmake`, `gradle`, `sh`, `ps1`, `psm1`, `psd1`, `bat`, `cmd`, `rs`, `py`, `go`, `java`, `kt`, `kts`, `swift`, `dart`, `zig`, `scala`, `r`, `js`, `mjs`, `cjs`, `ts`, `mts`, `cts`, `jsx`, `tsx`, `c`, `h`, `cpp`, `hpp`, `cs`, `rb`, `php`, `lua`, `vue`, `svelte`, `astro`, `glsl`, `wgsl`, `hlsl`, `gitignore`, `dockerignore`, `editorconfig`.
  - Extensionless developer files: `Dockerfile`, `Containerfile`, `Makefile`, `GNUmakefile`, `Justfile`, `Procfile`, `Rakefile`, `Gemfile`, `Vagrantfile`, `Jenkinsfile`.
  - Encodings are detected automatically via `chardetng` (handling UTF-8 BOM and legacy Chinese **GBK** documents cleanly).
- **Documents & Notebooks**:
  - **PDF (`.pdf`)** — Extracts embedded text per page via `pdf-extract` (preserving exact `Page N` boundaries); textless **image-only scanned PDFs** automatically fall back to background offline OCR via `Windows.Data.Pdf` + `Windows.Media.Ocr` (up to **25 pages per PDF**, 0 bytes of bundled model bloat).
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — Streaming XML extraction protected by zip-bomb memory caps (32 MB per entry / 96 MB per archive; legacy binary `.doc` / `.xls` / `.ppt` and password-protected files are skipped).
  - **Jupyter Notebooks (`.ipynb`)** — Cleanly extracts `code` and `markdown` cell sources while skipping embedded base64 image/HTML output noise.
- **Images (Offline OCR)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp` (up to `20 MB` per file) via `Windows.Media.Ocr` (`TryCreateFromUserProfileLanguages`). The `zh-Hans` Windows language pack covers mixed Chinese/English screenshots and scanned PDFs offline.
- **Default safeguards & Secret Firewall**: Skips `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, `.`-prefixed hidden directories, files over `20 MB` (configurable), and dehydrated cloud-only placeholders (OneDrive / iCloud / Synology Drive); hard-blocks `.env*` (while allowing `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, and private keys (`*.pem`, `*.key`, `id_rsa`) from entering the index.

---

## Performance & Footprint

| Metric | Measured Result | Scope |
|---|---|---|
| **Windows installer (`v1.4.0`)** | **~15 MB** (`14.66 MiB` measured in `v1.3.0`, `0 B` bundled OCR/vector models) | NSIS `dowse_*_x64-setup.exe` (bundles desktop app + CLI/MCP sidecar) |
| **Interactive & MCP query latency** | **`<15 ms`** typical lexical · **`<10 ms`** RRF `multi_search` fusion | Warm local Tantivy snapshot across multi-query RRF (`k=60`) and typeahead |
| **Text index build (10,000 files / 437.7 MB)** | **10.0–10.6 s** | Verified CLI baseline (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **Text + OCR build (15,100 files, incl. 5,100 images)** | **~46.6 s** (single pass) | All 5,100 images OCR'd inline; no pending second pass |
| **Cold CLI subprocess query (15,100-doc index)** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | Full process spawn + index open across single-word, CJK/English phrase, `ext:`, and zero-result queries |
| **Peak working set during full-corpus indexing** | **~327 MB** | Measured during the 15,100-doc full-corpus build |

<details>
<summary><b>Benchmark methodology &amp; version caveat</b></summary>

- Corpus benchmarks above are from a reproducible single-machine CLI run on `dowse 0.7.0` (2026-07-12, Intel Core i7-13700K / 24 logical cores / 64 GB RAM) across 10,000 text files (437.66 MB) + 5,100 synthetic 480×200 PNG images (89.8 MB), where isolated single-image OCR averaged ~170 ms and text-only index/corpus ratio measured `0.36`.
- Note: Since `v0.7.0`, `dowse` introduced schema `v6` (dedicated `name_chars` / `content_chars` / edge-ngram prefix fields for deterministic typeahead recall), generational atomic rebuilds, and `v1.3.0` in-memory WinRT OCR streams; these newer changes have not yet been re-benchmarked on the same corpus.

</details>

---

## Architecture

```text
                 ┌──────────────────────────────────────────────┐
                 │                    dowse                      │
                 │  library core: tantivy BM25 + RRF · jieba     │
                 │  & pinyin · chardetng · secret firewall       │
                 │  extractors (75+ code/pdf/docx/xlsx/pptx/     │
                 │  ipynb) · Windows.Data.Pdf + Media.Ocr        │
                 │  ──────────────────────────────────────────   │
                 │  CLI + MCP server (default `cli` feature)     │
                 └──────────────────────┬───────────────────────┘
                                        │ library API
                                        │ (default-features = false)
                                ┌───────┴────────┐
                                │    dowse-app    │
                                │ Tauri 2+Svelte5 │
                                └────────────────┘
```

- **Two crates**: `dowse` provides the indexing/search library plus the CLI & MCP binary (`cli` feature); `dowse-app` is a Tauri 2 + Svelte 5 desktop overlay depending strictly on the library core (`default-features = false`).
- **Two-tier indexing**: Runtime file-system events (500 ms debounce batching) + startup `mtime`/size reconciliation. On NTFS volumes with administrator rights, both tiers transparently upgrade to MFT enumeration + USN Journal; full rebuilds validate inside an isolated generation before atomically switching `active_generation`.

---

## Roadmap

| # | Milestone | Status |
|---|---|---|
| 1 | CLI indexing & search: Chinese segmentation, GBK detection, highlighting | ✅ Done |
| 2 | Desktop overlay: global hotkey, frameless opaque panel, keyboard navigation | ✅ Done |
| 3 | Incremental indexing: file watching, startup reconciliation | ✅ Done |
| 4 | Offline OCR pipeline: screenshot text into the index + zoom viewer | ✅ Done |
| 5 | Read-only MCP server for AI agents | ✅ Done |
| 6 | NTFS MFT / USN Journal fast path | ✅ Done *(admin fast path unverified on real hardware — see [design doc](docs/DESIGN-M6-NTFS快速层.md))* |
| 7 | Multi-root indexing, generational rebuilds, storage migration, cloud-placeholder skip | ✅ Done (`v0.9.0`–`v1.3.0`) |
| 8 | Scanned PDF offline OCR, filename pinyin, match stepper & editor line-jump, RRF `multi_search` + `recent_files` MCP & Secret Firewall | ✅ Done (`v1.4.0`) |
| 9 | Semantic search (embeddings, hybrid ranking) | 🔍 Exploring |

## Stack & Design Docs

- **Stack**: Rust (2024 edition) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba & pinyin · chardetng · Tauri 2 · Svelte 5 · `Windows.Data.Pdf` & `Windows.Media.Ocr` · Win32 (MFT / USN Journal)
- **Design docs (Chinese)**:
  - [M2 — Overlay](docs/DESIGN-M2-浮窗.md) · [M3 — Incremental Indexing](docs/DESIGN-M3-增量索引.md) · [M4 — OCR Pipeline](docs/DESIGN-M4-OCR管线.md) · [M5 — MCP Server](docs/DESIGN-M5-MCP.md) · [M6 — NTFS Fast Path](docs/DESIGN-M6-NTFS快速层.md) · [M7 — Multi-Root Indexing](docs/DESIGN-M7-多根索引.md)

## Privacy Policy

Your index and settings stay strictly on your own machine (`%LOCALAPPDATA%\dowse\data` by default, or any local folder chosen in Settings). Zero network requests, zero telemetry — verifiable in Resource Monitor or any firewall. Every release includes `checksums.txt` (SHA-256) for download verification. See [PRIVACY.md](PRIVACY.md) for full details.

## Contributing & License

Contributions, bug reports, and ideas are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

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
