# Dowse AI & MCP Search Benchmarks

Measured end-to-end on a Windows workstation across a real multi-repo development workspace, comparing `dowse mcp` (warm `stdio` JSON-RPC) against common non-indexed agent search approaches (`PowerShell`, `git grep`, and `Select-String`).

---

## Test Environment & Corpus

| Parameter | Measured Value |
|---|---|
| **OS & Transport** | Windows 11, local `dowse mcp` stdio JSON-RPC (5-run median) |
| **Workspace Scope** | 26 active repositories (code, Markdown, config, docs, images) |
| **Indexed Documents** | 9,911 files (`96.2 MB` on-disk Tantivy index) |
| **Screenshot OCR Corpus** | 230 PNG/JPG screenshots (`261 MB`, indexed offline with WinRT OCR) |
| **Active Workspace Rules** | `.gitignore` respected, oversized text capped at first `32 KB`, Secret Firewall enabled |

---

## Latency & Payload Comparison

| Agent Task | Baseline (Without Dowse) | With `dowse mcp` | Ratio / Result |
|---|---|---|---|
| **Single-repo search** *(1 Rust+Node repo, 1,197 filtered files, query `Reciprocal Rank Fusion`)* | `25,931.5 ms` (`Get-ChildItem -Recurse \| Where-Object \| Select-String`, 8 raw hits) | **`5.76 ms`** median (`5.44–89.8 ms`, searches all 26 repos; `1,740 B` / ~394 tokens) | **~4,500× faster** *(26× wider scope)* |
| **Naive unfiltered PowerShell** *(1 repo including `target/` & `node_modules/`)* | `23,233.9 ms` (`files_scanned=0`, capped while listing directories before reading file #1) | **`5.76 ms`** (automatically skips `.gitignore` & build folders) | Never stalls on dependency trees |
| **Cross-repo code search** *(looping across 25 Git repos)* | `4,789.1 ms` (`git grep -n -F`, 12 unsorted matches, `3,857 B`; skips untracked/docs) | **`5.76 ms`** (1 MCP call, BM25 Top 5 + `first_line`, `1,740 B` / ~394 tokens) | **~830× faster · <½ context** |
| **Bilingual / synonym recall** *(3 concurrent queries: `Secret Firewall`, `密钥防火墙`, `.env private key block`)* | `3+` sequential tool turns + manual dedupe | **`76.13 ms`** median (`74.42–76.89 ms`, single `multi_search` RRF `k=60` over 44 candidates → Top 5; `2,178 B` / ~502 tokens) | **1 call vs. 3+ turns** |
| **Compressed PDF body text** *(searching `Dashboard` inside a binary PDF spec)* | `28.1 ms`, **`0 hits`** (`Select-String` cannot read compressed PDF streams) | **`3.48 ms`** median (`3.36–6.73 ms`, returns `first_page: 1` + excerpt; `565 B` / ~105 tokens) | **0 hits → direct page anchor** |
| **230 screenshots** *(`261 MB`, Chinese text query)* | `14,713.2 ms`, **`0 hits`** (`Select-String`; sending 230 images to vision models costs ~200k+ tokens) | **`4.63 ms`** median (`4.27–6.85 ms`, offline OCR snippet; `810 B` / ~138 tokens; 0 uploads) | **~3,170× faster · 99.9%+ tokens saved** |
| **Zero-keyword recent work timeline** *("fix the screenshot I just took")* | Cross-repo `Get-ChildItem -Recurse \| Sort-Object LastWriteTime` (tens of seconds, no OCR) | **`3.25 ms`** median (`3.08–4.05 ms`, `recent_files` with inline OCR excerpts; `2,970 B` / ~685 tokens) | Instant timeline recall |
| **One-shot cold CLI query** *(`dowse search "Reciprocal Rank Fusion" -n 5`)* | — | **`88.63 ms`** (`1,415 B` stdout) | Sub-100 ms cold start |
| **MCP server startup** *(`initialize` handshake)* | — | **`17.30 ms`** | Instant session attach |

---

## Why This Matters for AI Coding Agents

1. **Eliminates Windows PowerShell recursive stalls**: In PowerShell, `Where-Object` filters *after* `Get-ChildItem -Recurse` walks the filesystem. Touching `target/`, `node_modules/`, or large artifact directories easily stalls an agent for 23–26 seconds on a single repo. Dowse indexes with `.gitignore`/`.dowseignore` and directory rules up front so `search` stays under 6 ms across 26 repos.
2. **Cuts wasted context tokens via jump anchors**: Instead of returning thousands of unsorted lines or forcing full-file reads, `search` and `multi_search` return ranked excerpts plus `first_line` / `first_page` anchors (`~105–502` estimated tokens per call). Agents jump straight to the matching range via `read_file_chunk` or editor tools.
3. **Unlocks non-text formats 100% offline**: `git grep` and `ripgrep` return zero matches on compressed PDFs, Office documents, and PNG/JPG error screenshots. Dowse indexes those streams and WinRT OCR text locally in advance so agents search images in `4.63 ms` without uploading screenshots to vision APIs.

---

## Reproducing the Measurements

### Dowse MCP & CLI

- Start `dowse mcp` over `stdio`, run `initialize` + `notifications/initialized`, warm up `index_status` once, and execute 5 calls per tool (`search`, `multi_search`, `recent_files`), recording median wall-clock duration and UTF-8 JSON response byte size (`est_tokens = len(text) // 4`).
- Run `dowse search "Reciprocal Rank Fusion" -n 5` in a fresh process for cold-start timing.

### Baseline Commands

1. **Filtered single-repo PowerShell**:
   ```powershell
   Get-ChildItem C:\Users\lut\dowse -Recurse -File |
     Where-Object { $_.FullName -notmatch '\\(target|node_modules|\.git|\.omc|\.playwright-mcp)\\' } |
     Select-String -SimpleMatch "Reciprocal Rank Fusion"
   ```
2. **25-repo `git grep` loop**:
   ```powershell
   foreach ($r in $repos) { git -C "C:\Users\lut\$r" grep -n -F "Reciprocal Rank Fusion" }
   ```
3. **PDF & Screenshot `Select-String`**:
   ```powershell
   Select-String -Path <pdf-path> -SimpleMatch "Dashboard"
   Get-ChildItem <images-dir> -File | Select-String -SimpleMatch "<query>"
   ```
