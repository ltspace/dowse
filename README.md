English | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Local full-text &amp; screenshot OCR search for Windows — 15 MB, 100% offline, one hotkey away.</strong><br>
  Search file names, PDF/Office documents, source code, and text inside screenshots in milliseconds, or expose your local index to AI agents via a read-only MCP server.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Download v1.3.0</strong></a> ·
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

1. **Persistent full-content index** — Keep file names, document bodies, code, and image OCR text pre-indexed locally in Tantivy so full-text queries return in milliseconds.
2. **Offline screenshot OCR on ordinary PCs** — Recognize text inside PNG/JPG/WebP/BMP images locally with `Windows.Media.Ocr` — no Copilot+ NPU, no cloud uploads, no extra runtime.
3. **One local index for humans and AI** — Summon the desktop overlay with `Alt+\``, query from the CLI, or connect Claude / Cursor / Codex via the built-in read-only `dowse mcp` server.

| Capability | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows Search | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| Open source & zero telemetry | ✓ (`MIT / Apache-2.0`) | ✗ (closed-source freeware) | ✗ (closed-source; analytics noted in GUI) | ✗ (OS built-in) | ✓ (EPL / GPL) |
| File name & instant search | ✓ | ✓ (fastest MFT filename index) | ✓ | ✓ | ✓ |
| Persistent document full-text | ✓ (on-disk Tantivy BM25) | 1.4: on-demand · 1.5α: opt-in in-RAM (~1 GB scope recommended) | ✓ (broad formats) | depends on indexed folders & IFilters | ✓ (Java / C+SQLite or ES) |
| Offline screenshot / image OCR | ✓ (built-in `Windows.Media.Ocr`, no extra pack) | ✗ (no native OCR) | separate OCR build | OS / version dependent | DocFetcher: ✗ · sist2: optional Tesseract |
| Chinese segmentation & GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (literal / substring) | ✓ | limited | DocFetcher: limited · sist2: trigrams |
| Global hotkey overlay | ✓ (`Alt+\`` + zoom/OCR viewer) | ✓ | ✗ (standard window) | ✓ (`Win` key) | ✗ (Java window / Web UI) |
| Built-in AI MCP server + CLI | ✓ (`dowse mcp` + CLI in `PATH`) | CLI (`es`), no built-in MCP | ✗ | ✗ | sist2: CLI/Web, no MCP |
| Cloud placeholder protection | ✓ (skips OneDrive/iCloud placeholders by default) | metadata-only safe | depends on config | OS-managed | ✗ (may hydrate cloud files) |
| Windows footprint | ✓ (Rust + Tauri 2, `14.66 MiB`) | ✓ (tiny C/C++) | larger with OCR pack | OS built-in | Java VM / Linux-first (Web UI or Docker) |

**How dowse fits alongside other tools:**

- **Complements launchers (`Listary`, `Flow Launcher`, `Raycast for Windows`)**: Launchers excel at app launching, clipboard history, and plugins, but rely on filenames, Windows Search, or manual region OCR rather than maintaining a persistent disk full-text + image OCR index.
- **Lighter & more deterministic than local RAG / MCP-only stacks (`ripgrep-all`, Python/vector MCPs)**: `rga` scans PDFs on demand without a persistent index, while vector/RAG stacks require GB-scale models and Python/Ollama runtimes. `dowse` gives both humans (`Alt+\``) and AI agents (`dowse mcp`) one shared `14.66 MiB` native index.

---

## Features

| | |
|---|---|
| 🔍 **Instant file & typeahead search** | Prefix and CJK character recall plus BM25 relevance ranking, right as you type |
| 📄 **Document & code full-text** | Plain text, Markdown, 37 built-in text/code formats (+ custom extensions), PDF, DOCX, XLSX, PPTX |
| 🖼️ **Offline screenshot OCR & zoom viewer** | Extracts text inside PNG/JPG/WebP/BMP locally via `Windows.Media.Ocr`; inline image preview with 1%–800% zoom/pan viewer and highlighted OCR drawer |
| 🈶 **Chinese word segmentation & GBK** | `jieba` segmentation + BM25 ranking (not trigrams), plus automatic `chardetng` encoding detection for legacy GBK files |
| ⚡ **Incremental & cloud-safe indexing** | Live file watching + startup `mtime`/size reconciliation; NTFS MFT/USN fast path (admin); skips dehydrated OneDrive / iCloud / Synology Drive cloud-only placeholders by default |
| 🛡️ **Crash-safe rebuilds & storage migration** | Full rebuilds write and validate into an isolated generation before atomically flipping pointers; migrate index storage safely in Settings (`copy → verify → switch`), synced automatically across Desktop, CLI, and MCP |
| 🤖 **Read-only MCP server** | Exposes `search`, `preview`, `read_file_chunk`, and `index_status` to AI agents over `stdio` without write contention |
| 🔒 **Local-first & zero telemetry** | Index lives on your own disk; zero network requests, zero telemetry, reproducible SHA-256 release checksums |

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
      <img src="docs/screenshots/settings.png" alt="Dowse Settings panel with Framed Sheet and Smoked Mica themes, hotkey, startup, language, and index storage location controls">
      <br><sub><b>Dual Themes, Settings &amp; Storage Migration</b> — Switch live between Framed Sheet &amp; Smoked Mica themes, rebind hotkeys, skip cloud placeholders, and migrate index storage</sub>
    </td>
  </tr>
</table>

---

## Quick Start

### 1. Windows Installer (Recommended)

Download `dowse_*_x64-setup.exe` (`14.66 MiB` for `v1.3.0`, verified by `checksums.txt`) from the [latest GitHub Release](https://github.com/ltspace/dowse/releases/latest), run it, and press `Alt+\`` to summon the overlay.

The installer also **bundles the `dowse` CLI sidecar and adds it to your user `PATH` automatically**, so `dowse` and `dowse mcp` work from any terminal right after installation.

> [!NOTE]
> The installer is currently unsigned, so Windows SmartScreen may show a warning on first launch. Click **More info** → **Run anyway** to proceed, or verify the file against the `checksums.txt` SHA-256 published with each release.

### 2. CLI via Cargo (Rust 1.89+)

Install the latest `v1.3.0` CLI directly from Git:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Note: `crates.io` currently hosts `dowse` `v0.10.0`; install from Git or a local checkout for `v1.3.0` features.)*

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

## Overlay Controls & Shortcuts

The overlay remembers custom window size (clamped safely to the active monitor), resizable split-pane ratio, and last 10 local searches (shown when the input is empty). Results paginate in pages of 50 (`‹ 1 / N ›`), and right-clicking any row opens an Explorer-style context menu.

| Shortcut | Action |
|---|---|
| `Alt+\`` | Summon / hide overlay (rebindable in Settings) |
| `F11` (or maximize button / double-click title bar) | Maximize / restore window |
| `↑` / `↓` | Select result (crosses 50-item page boundaries at top/bottom) |
| `Enter` | Open file (or reuse highlighted recent search) |
| `Ctrl+Enter` | Reveal file in Explorer |
| `Ctrl+C` | Copy full file path |
| `Delete` | Remove selected entry from Recent Searches |
| `Ctrl+P` / `Ctrl+S` | Cycle file-type filter (`All` / `Documents` / `Code` / `Images`) / Sort order |
| `Ctrl+D` | Pin / unpin window for the current session |
| `Ctrl+,` / `Ctrl+/` | Open Settings (General & Index rules) / Keyboard shortcut cheat sheet |
| `Esc` | Close image zoom viewer / modal / menu, or hide overlay |

---

## MCP Server for AI Agents

`dowse mcp` starts a **strictly read-only** [Model Context Protocol](https://modelcontextprotocol.io) server over `stdio`. Every call reloads the reader against the active generation and dynamically resolves your configured `storage_dir` (`config.json` or `DOWSE_INDEX_DIR`), so it runs safely alongside the desktop app or `dowse watch` with zero write contention.

**Claude Code (one-liner):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
```

**Claude Desktop / Cursor / generic MCP client (`mcpServers` JSON):**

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
| `search` | Search the local index | `query`, `limit` (`1..=100`), `offset` (`<= 10000`), comma-separated `ext`, `sort` (`relevance` / `mtime` / `size`), `total_hits` |
| `preview` | Context snippet & metadata | ~1,500-char highlighted `«»` excerpt, byte size, `mtime_unix_ms`, `kind` |
| `read_file_chunk` | Paginated snapshot reading | `offset_chars` + `max_chars` (`1..=8000`) read strictly from the indexed snapshot — never opens arbitrary disk paths |
| `index_status` | Index diagnostics | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, active rules |

---

## Supported Formats & Chinese Text Handling

- **Plain text & source code (37 built-in extensions + custom `extra_text_exts`)**: `txt`, `md`, `markdown`, `log`, `csv`, `tsv`, `json`, `toml`, `yaml`, `yml`, `ini`, `cfg`, `conf`, `xml`, `html`, `htm`, `sql`, `sh`, `ps1`, `bat`, `rs`, `py`, `go`, `java`, `js`, `ts`, `jsx`, `tsx`, `c`, `h`, `cpp`, `hpp`, `cs`, `rb`, `php`, `lua`, `vue`. Encodings are detected automatically via `chardetng` (handling UTF-8 BOM and legacy Chinese **GBK** documents cleanly).
- **Documents**:
  - **PDF (`.pdf`)** — Extracts embedded text layers via `pdf-extract` *(image-only scanned PDFs are not OCR'd page-by-page)*.
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — Streaming XML extraction *(legacy binary `.doc` / `.xls` / `.ppt` and password-protected files are not supported)*.
- **Images (Offline OCR)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp` (up to `20 MB` per file) via `Windows.Media.Ocr` (`TryCreateFromUserProfileLanguages`). The `zh-Hans` language pack covers mixed Chinese/English screenshots offline.
- **Default safeguards**: Automatically skips `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, `.`-prefixed hidden directories, files over `20 MB` (configurable), and dehydrated cloud-only placeholders (OneDrive / iCloud / Synology Drive).

---

## Performance & Footprint

| Metric | Measured Result | Scope |
|---|---|---|
| **Windows installer (`v1.3.0`)** | **14.66 MiB** (`15,374,023` bytes) | Published `dowse_1.3.0_x64-setup.exe` (bundles desktop app + CLI/MCP sidecar) |
| **Text index build (10,000 files / 437.7 MB)** | **10.0–10.6 s** | Verified CLI baseline (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **Text + OCR build (15,100 files, incl. 5,100 images)** | **~46.6 s** (single pass) | All 5,100 images OCR'd inline; no pending second pass |
| **Query latency (15,100-doc index)** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | Across single-word, CJK/English phrase, multi-word AND, `ext:`, and zero-result queries |
| **Peak working set during full-corpus indexing** | **~327 MB** | Measured during the 15,100-doc full-corpus build |

<details>
<summary><b>Benchmark methodology &amp; version caveat</b></summary>

- Corpus benchmarks above are from a reproducible single-machine CLI run on `dowse 0.7.0` (2026-07-12, Intel Core i7-13700K / 24 logical cores / 64 GB RAM) across 10,000 text files (437.66 MB) + 5,100 synthetic 480×200 PNG images (89.8 MB), where isolated single-image OCR averaged ~170 ms and text-only index/corpus ratio measured `0.36`.
- Note: Since `v0.7.0`, `dowse` introduced schema `v6` (dedicated `name_chars` / `content_chars` / edge-ngram prefix fields for deterministic typeahead recall), generational atomic rebuilds, and `v1.3.0` in-memory WinRT OCR streams; these newer changes have not yet been re-benchmarked on the same corpus.

</details>

---

## Architecture

```text
                 ┌─────────────────────────────────────────┐
                 │                   dowse                   │
                 │  library core: tantivy index · jieba      │
                 │  segmentation · chardetng · extractors    │
                 │  (txt/md/code/pdf/docx/xlsx/pptx) · OCR   │
                 │  ─────────────────────────────────────    │
                 │  CLI + MCP server (default `cli` feature) │
                 └────────────────────┬────────────────────┘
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
| 8 | Semantic search (embeddings, hybrid ranking) | 🔍 Exploring |

## Stack & Design Docs

- **Stack**: Rust (2024 edition) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba · chardetng · Tauri 2 · Svelte 5 · `Windows.Media.Ocr` · Win32 (MFT / USN Journal)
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
