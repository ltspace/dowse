English | [简体中文](docs/i18n/README.zh-CN.md) | [日本語](docs/i18n/README.ja.md) | [한국어](docs/i18n/README.ko.md) | [Español](docs/i18n/README.es.md) | [Italiano](docs/i18n/README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse logo">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Search the text inside your PDFs, Office docs, code, and screenshots. A ~15 MB Windows app that works offline, for you and your AI agents.</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Download v1.6.0 (~15 MB)</strong></a> ·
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

### Desktop app (`` Alt+` `` from anywhere)

1. Download `dowse_*_x64-setup.exe` (`~15 MB`) from the **[Latest Release](https://github.com/ltspace/dowse/releases/latest)**.
2. Run it, press **`` Alt+` ``** to open the overlay, and pick **Desktop / Documents / Downloads** (or any work folder) to index.
3. The installer also puts the `dowse` CLI and the `dowse mcp` server on your user `PATH`.

> [!NOTE]
> The installer isn't code-signed yet. If Windows SmartScreen stops it on first run, click **More info → Run anyway**, or check its SHA-256 against `checksums.txt`.

### Connect your AI agent (`dowse mcp`)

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

**Install the CLI with Cargo (Rust 1.89+):**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(`crates.io` still has `v0.10.0`. For `v1.6.0`+ features, install from Git or a local checkout.)*

**Build the desktop app and CLI from source (Rust 1.89+ and Node.js LTS):**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## Why dowse

### 1. Search the text in screenshots and scanned PDFs

A chat screenshot saved as `Screenshot (42).png`. A scanned PDF with no selectable text. Filename launchers can't see what either one says. dowse runs the text recognition built into Windows in the background (up to 25 pages per scanned PDF). It runs on your own machine with what Windows already ships, so it works offline on any Windows PC, Copilot+ or not, and the images and their text stay on your disk.

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="Dowse demo: find an error code inside a Slack screenshot via offline OCR and jump straight to the matching PDF policy">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="Dowse image OCR preview with 1%-800% zoom viewer and highlighted OCR text drawer">
      <br><sub><b>1%–800% zoom and text panel</b> — read tiny print, copy the matched lines</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Dowse 3-tab Settings panel with General, Index &amp; Rules, and AI / MCP">
      <br><sub><b>Three-tab Settings (<code>Ctrl+,</code>)</b> — themes, 80%–150% UI zoom, line-jump editor, multiple folders, one-click MCP</sub>
    </td>
  </tr>
</table>

### 2. Press `` Alt+` ``, preview the hit, open the exact line

Type pinyin (`baoxiao`, `bxgf`), Chinese, Japanese or Korean text, words from legacy GBK files, or code symbols. In a long file, `Alt+↑/↓` steps through the hits, each tagged with its `Page N` or syntax-highlighted `Line N`. **`Ctrl+Shift+Enter`** opens `file:line` in the editor you pick: VS Code, Antigravity IDE, Cursor, Windsurf, Trae, Zed, Sublime Text, Notepad++, JetBrains IDEs, or any custom app. `Ctrl+=` / `Ctrl+-` scales the UI on its own, from `80%` to `150%`.

Big code workspaces stay manageable. dowse follows **`.gitignore` / `.dowseignore`**, reads only the first **32 KB** of noisy logs and CSVs, and skips cloud-only placeholders (OneDrive / iCloud / Synology). It comes with **4 rule presets** you can share as JSON, and `dowse inspect` shows what a folder would add to the index before you commit to it.

<p align="center">
  <img src="docs/screenshots/hero.png" alt="Dowse desktop overlay showing live search results, syntax-highlighted preview, match stepper, and editor line-jump pill">
</p>

### 3. Give AI agents a local index instead of a 1 GB model

Left alone, an agent greps the disk file by file, or leans on a local vector stack that weighs a gigabyte. `dowse mcp` serves the index you already have over `stdio`, so an agent can handle requests like:

- *"Fix the error in the screenshot I just saved."* (`3.25 ms` recent-file lookup that returns the screenshot's text)
- *"Find the rate-limiter PDF spec and matching implementation in this workspace."* (`<10 ms` parallel synonym search, with page and line numbers)
- *"Draft my weekly update from docs I edited this week."* (built-in `weekly-work-digest` prompt)

**Measured on 26 real projects (9,911 files) on Windows:**

| Task | Without Dowse | With Dowse | Speedup |
|---|---|---|---|
| **Search one code project** | `25,932 ms` | **`5.8 ms`** *(all 26 projects)* | **4,500×** |
| **Search across 25 projects** | `4,789 ms` | **`5.8 ms`** | **830×** |
| **Search 230 screenshots** | `14,713 ms` *(0 hits)* | **`4.6 ms`** | **3,170×** |
| **Search inside PDFs** | `0 hits` | **`3.5 ms`** | **Direct hit** |

[Full benchmark methodology, token breakdown & raw numbers →](docs/BENCHMARKS.md)

**Read-only, and it keeps away from secrets.** `read_file_chunk` reads only text that is already in the index, never an arbitrary path on disk. These files are never indexed: `.env*` (except `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, and private keys (`*.pem`, `*.key`, `id_rsa`).

---

## How it compares

| | dowse | Everything | Windows Search | Local vector RAG / raw grep |
|---|---|---|---|---|
| **Open source / telemetry** | Yes, MIT / Apache-2.0; no telemetry | No, closed freeware | No, part of Windows | Varies |
| **Searches file contents** | Yes, local on-disk index, `<15 ms` | 1.4: on demand; 1.5α: kept in RAM | Depends on installed IFilters | Slow scans, or GB-sized models |
| **Text in screenshots and scanned PDFs** | Yes, Windows' built-in OCR (up to 25 scanned PDF pages) | No | Depends on the OS | Needs a separate OCR setup |
| **Hotkey overlay, jump to line** | `` Alt+` `` overlay; opens the line in your chosen editor | Filenames only | `Win` key menu | CLI / API only |
| **AI agent access** | Read-only MCP; `.env*` and private keys stay out of the index | `es` CLI only | No | grep reads secrets; vector stacks want a GPU |
| **Size** | ~15 MB installer | Tiny | Built into Windows | 1 GB+ models and runtime |

---

## Reference (Expand as Needed)

<details>
<summary><b>Keyboard Shortcuts &amp; Search Syntax</b></summary>

| Shortcut | Action |
|---|---|
| `` Alt+` `` | Show / hide the overlay (rebindable in Settings) |
| `Ctrl+Shift+Enter` (or click `Line N`) | Open `file:line` in your configured editor |
| `Alt+↑` / `Alt+↓` | Step between matches (`1 / N`) inside a file |
| `↑` / `↓` / `Enter` | Select a result (crosses 50-item pages) / Open with the default app |
| `Ctrl+Enter` / `Ctrl+C` | Reveal in File Explorer / Copy full path |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | Type filter (`All`/`Docs`/`Code`/`Images`/`Videos`/`Audio`) / Sort / Pin window |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | Maximize / Settings / Shortcut sheet / Close or hide |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | UI zoom (`80%`–`150%`, numpad works) / Reset to `100%` |

**Query syntax (same in the overlay, CLI, and MCP):**

| Syntax | Meaning | Example |
|---|---|---|
| Space, `,`, or `，` | All terms must match (commas inside quotes are literal) | `quarterly budget`, `"dog", "cat"` |
| `"..."` | Exact phrase | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Match body and OCR text only (ignore filename-only hits) | `text:deadline`, `content:"dark mode"` |
| `path:` / `ext:` | Match path tokens / filter by extension | `path:reports ext:md` |
| `mtime:` / `size:` | Filter by modified date or size (`b`/`kb`/`mb`/`gb`) | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-term` / `NOT` | Uppercase `OR` for either; exclude terms | `a OR b`, `proposal -draft` |
| Videos & audio | Found by file name and the names of the two closest folders; subtitles inside videos and MP3 tags can be turned on per folder | `road trip` → `road-trip\Sunset - Road Tripping.webm` |
| Accents | Case and Latin/Greek accents are ignored, both ways | `resume` ↔ `résumé`, `coeur` ↔ `cœur` |
| Chinese pinyin | Match Chinese filenames by full pinyin or initials | `bxgf`, `baoxiao`, `yinhang` |

</details>

<details>
<summary><b>CLI Quick Reference, Workspace Presets &amp; Supported Formats</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # dry-run size & noise estimate before indexing
dowse add E:\projects --gitignore true --ocr false  # add a root incrementally with per-root overrides
dowse index D:\docs                                 # full crash-safe generational rebuild + OCR
dowse roots rebuild                                 # rebuild every registered root in one atomic pass
dowse roots list                                    # inspect or toggle per-root .gitignore / OCR policies
dowse rules preset list                             # code-workspace / docs-archive / hybrid / minimal-clean
dowse rules preset apply code-workspace             # apply preset, or export/import shareable JSON files
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse rules set --save-every-min 10                 # save long folder syncs every 10 min (default 5)
dowse rules set --read-threads 4                    # files read at once (default 0 = automatic)
dowse search 'text:限流 ext:md,rs'                   # query from terminal
dowse status                                        # show index location, doc count, roots, and rules
dowse --lang fr status                              # display language: en, fr or zh (or set DOWSE_LANG)
dowse watch                                         # foreground file watcher + background OCR
dowse mcp                                           # start read-only stdio MCP server
```

- **Formats**: PDF (text layers, plus OCR for up to 25 pages of scanned PDFs), Office Open XML (`docx`/`xlsx`/`pptx`, with 32 MB/96 MB zip-bomb caps), Jupyter `.ipynb` cells (base64 images skipped), 78 code/config/shader formats (`rs`, `py`, `ts`, `svelte`, `astro`, `tf`, `wgsl`, etc.), extensionless `Dockerfile`/`Makefile`/`Justfile`, UTF-8 BOM and GBK detection (`chardetng`), and offline OCR for PNG/JPG/WebP/BMP.
- **Skipped by default**: `.git`, `node_modules`, `target`, `.venv`, `__pycache__`, `.gitignore`/`.dowseignore` matches, `exclude_exts`, text past the size cap (first 32 KB kept by default), dehydrated cloud placeholders, and `.env*`/private-key secrets.

</details>

<details>
<summary><b>MCP Tools, Built-in Prompts &amp; Benchmarks</b></summary>

| Tool | Purpose | Key capabilities |
|---|---|---|
| `multi_search` | Parallel synonym search | 1–10 queries fused via RRF (`k=60`) in `<10 ms`; `ext`, `exclude_ext`, `path_prefix`, `exclude_path`, `first_line`/`first_page` |
| `recent_files` | Timeline, no keywords needed | `"30m"`/`"24h"`/`"7d"`, `kind="image"`/`"text"`, `ext`, `path_prefix`, inline OCR/text excerpts |
| `search` | Deterministic BM25 | Full query syntax + `path_prefix`, `exclude_path`, `ext`/`exclude_ext`, sorting, `first_line`/`first_page` |
| `preview` | Hit window anchors | Highlighted `«»` windows with PDF `page`, code `line`, and Unicode `char_offset` |
| `read_file_chunk` | Snapshot reader | `offset_chars` + `max_chars` (`1..=8000`) from indexed snapshots only |
| `index_status` | Index diagnostics | Document count, registered `roots`, disk usage, and active firewall/exclusion rules |

Built-in MCP prompts (`AI / MCP` tab in `Ctrl+,` Settings): `inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`.

| Metric | Measured Result | Notes |
|---|---|---|
| **Windows installer (`v1.6.0`)** | **~15 MB** (`0 B` bundled models) | NSIS installer (desktop app + CLI/MCP sidecar) |
| **Warm query latency** | **`<15 ms`** search · **`<10 ms`** RRF | Local Tantivy snapshot (`k=60`) |
| **CLI text build (10k files / 437.7 MB)** | **10.0–10.6 s** | `v0.7.0` CLI baseline (i7-13700K, 64 GB RAM) |
| **CLI text + OCR (15.1k files, 5.1k PNGs)** | **~46.6 s** (single pass, **~327 MB** RAM) | Pre-schema `v6` / pre-generational `v0.7.0` baseline |

</details>

<details>
<summary><b>Architecture, Design Docs &amp; Roadmap</b></summary>

- **Two crates**: `dowse` (Tantivy BM25 + RRF core, `jieba`/pinyin, `chardetng`, extractors, Secret Firewall, WinRT OCR, CLI & MCP) and `dowse-app` (Tauri 2 + Svelte 5 desktop overlay that talks to the core only through the library API).
- **Two-tier sync**: live file watching (`500 ms` debounce) plus startup reconciliation, upgrading to NTFS MFT / USN Journal when run as admin. Full rebuilds switch generations atomically (`active_generation`), and moving the index to another drive goes `copy → verify → switch`.
- **Design docs (Chinese)**: [M2 — Overlay](docs/DESIGN-M2-浮窗.md) · [M3 — Incremental Indexing](docs/DESIGN-M3-增量索引.md) · [M4 — OCR Pipeline](docs/DESIGN-M4-OCR管线.md) · [M5 — MCP Server](docs/DESIGN-M5-MCP.md) · [M6 — NTFS Fast Path](docs/DESIGN-M6-NTFS快速层.md) · [M7 — Multi-Root Indexing](docs/DESIGN-M7-多根索引.md)
- **Roadmap**: shipped in `v1.6.0`: M1–M8, workspace hygiene, presets, `inspect`, per-root overrides, configurable editor line-jump, UI polish · exploring: semantic search / hybrid ranking.

</details>

---

## Privacy

Your index and settings stay on your machine (`%LOCALAPPDATA%\dowse\data` by default; you can move it in Settings). dowse sends nothing over the network and collects no telemetry. Every release ships a SHA-256 `checksums.txt` you can verify. See [PRIVACY.md](docs/PRIVACY.md).

## Contributing

Issues, pull requests, and feedback are welcome. See [CONTRIBUTING.md](.github/CONTRIBUTING.md).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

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
  If dowse saves you some digging, a ⭐ on GitHub or a note in <a href="https://github.com/ltspace/dowse/issues">Issues</a> helps.
</p>
