[English](README.md) | [简体中文](README.zh-CN.md) | 日本語 | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse ロゴ">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Windows 向けのローカル全文・スキャン PDF・スクリーンショット OCR 検索 — 約 15 MB・完全オフライン・ホットキーひとつで即座に呼び出し。</strong><br>
  ファイル名（中国語ピンイン対応）、PDF / Office 文書、75 種以上のソースコード、スクリーンショット内の文字をミリ秒単位で検索し、一致行をエディターで直接開くほか、読み取り専用の MCP サーバーとして AI コーディングエージェントにローカルマルチモーダル記憶を提供します。
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>v1.4.0 をダウンロード</strong></a> ·
  <a href="https://lter.space/dowse/en/">公式サイト</a> ·
  <a href="https://lter.space/dowse/en/guide/">ユーザーガイド</a> ·
  <a href="#mcp-サーバー">MCP セットアップ</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="最新リリース"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="総ダウンロード数"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub stars"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI ステータス"></a>
  <a href="#ライセンス"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="ライセンス"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="プラットフォーム: Windows">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.89%2B%20(2024)-orange?logo=rust&logoColor=white" alt="Rust 1.89+ (2024 edition)"></a>
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP サーバースコア"></a>
</p>

<p align="center">
  <a href="#他ツールとの比較">他ツールとの比較</a> ·
  <a href="#主な機能">主な機能</a> ·
  <a href="#クイックスタート">クイックスタート</a> ·
  <a href="#検索構文">検索構文</a> ·
  <a href="#オーバーレイのショートカット">ショートカット</a> ·
  <a href="#mcp-サーバー">MCP 連携</a> ·
  <a href="#対応フォーマットと制限事項">対応フォーマット</a> ·
  <a href="#パフォーマンス指標">パフォーマンス</a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="opencode コードベースを検索する Dowse ライブデモ：インクリメンタル検索、TypeScript コードプレビュー、画像 OCR プレビューと拡大ビューアー、設定画面">
</p>

---

## 他ツールとの比較

| 機能・特性 | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows Search | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| オープンソース & テレメトリゼロ | ✓ (`MIT / Apache-2.0`) | ✗（クローズドソース・フリーウェア） | ✗（クローズドソース・GUI にアナリティクス記載あり） | ✗（OS 標準機能） | ✓ (`EPL / GPL`) |
| ファイル名・ピンイン・高速検索 | ✓（中国語フルピンイン & 頭文字対応） | ✓（最速の MFT ファイル名インデックス） | ✓ | ✓ | ✓ |
| 永続的な文書全文インデックス | ✓（ディスク上の Tantivy BM25：PDF / Office / `.ipynb` / 75+ コード） | 1.4: オンデマンド · 1.5α: オプトインのメモリ内（推奨 ~1 GB 範囲） | ✓（幅広い形式） | インデックス対象フォルダーと IFilter に依存 | ✓（Java / C+SQLite または ES） |
| オフライン画像 & スキャン PDF OCR | ✓（内蔵 `Windows.Data.Pdf` + `Windows.Media.Ocr`・モデル同梱 0 B） | ✗（ネイティブ OCR なし） | 別ビルドの OCR 版 | OS / バージョン依存 | DocFetcher: ✗ · sist2: 任意で Tesseract |
| 中国語分かち書き & GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | —（リテラル / 部分一致） | ✓ | 限定的 | DocFetcher: 限定的 · sist2: trigram |
| ホットキー浮動ウィンドウ & エディター行ジャンプ | ✓（`Alt+\`` + `Page`/`Line` ステッパー + Cursor/VS Code 行ジャンプ） | ✓（ファイル名ウィンドウ） | ✗（通常ウィンドウ） | ✓（`Win` キー） | ✗（Java ウィンドウ / Web UI） |
| 内蔵 AI MCP サーバー + CLI | ✓（`dowse mcp`：RRF `multi_search`・`recent_files`・秘密情報ファイアウォール + CLI） | CLI（`es`）、内蔵 MCP なし | ✗ | ✗ | sist2: CLI/Web のみ、MCP なし |
| クラウド & 秘密情報保護 | ✓（クラウドプレースホルダー除外 + `.env*` / 秘密鍵をブロック） | メタデータのみで安全 | 設定に依存 | OS 管理 | ✗（クラウドファイルを実体化する可能性あり） |
| Windows フットプリント | ✓（Rust + Tauri 2、約 `15 MB`） | ✓（超軽量 C/C++） | OCR パック込みで大容量 | OS 標準搭載 | Java VM / Linux 主体（Web UI または Docker） |

**他ツールとの併用・使い分け：**

- **ランチャー（`Listary`、`Flow Launcher`、`Raycast for Windows`）を補完**：ランチャーはアプリ起動、クリップボード履歴、プラグイン連携に優れていますが、`dowse` は永続的なディスク全文・スキャン PDF・画像 OCR インデックスに加え、ファイル内一致ステッパー（`Alt+↑/↓`）と Cursor / VS Code への直接行ジャンプ（`Ctrl+Shift+Enter`）を提供します。
- **1 GB 級のローカルベクトル RAG や素の `filesystem` MCP（`ripgrep-all`、Python / Ollama RAG）より軽量で安全**：`rga` は都度 PDF を再スキャンし、ベクトル RAG は GB 単位のモデルと GPU/RAM を消費します。`dowse` は約 `15 MB` の単一バイナリで `<10 ms` の RRF 並列類義語融合（`multi_search`）、ゼロキーワードタイムライン（`recent_files`）、`char_offset` アンカー読解を人間（`Alt+\``）と AI エージェント（`dowse mcp`）の双方に提供します。

---

## 主な機能

| | |
|---|---|
| 🔍 **高速インクリメンタル & ピンイン検索** | 前方一致・CJK 文字リコール・BM25 ランキングに加え、本文インデックスを肥大化させない中国語ファイル名のフルピンイン / 頭文字検索（`baoxiao`、`bxgf`、`yinhang` / `xingdong` などの多音字対応） |
| 📄 **幅広い文書・Notebook & 75+ コード形式** | PDF、DOCX/XLSX/PPTX（32 MB/96 MB zip ボム上限付き）、`.ipynb` Jupyter セル（base64 画像ノイズを除外）、75 種以上のコード / シェーダー / 設定拡張子（`.svelte`、`.astro`、`.kt`、`.swift`、`.zig`、`.proto`、`.tf`、`.wgsl` 等）、拡張子なしの `Dockerfile` / `Makefile` / `Justfile` |
| 🖼️ **画像 & スキャン PDF のオフライン OCR** | `Windows.Data.Pdf` + `Windows.Media.Ocr` により PNG / JPG / WebP / BMP およびテキスト層のない**スキャン PDF**（押印契約書・請求書・通知書など、1 ファイル最大 25 ページ）をローカル認識（同梱モデル 0 B）。1%〜800% ズーム・パン対応ビューアーとハイライト付き OCR ドロワー内蔵 |
| 🎯 **ファイル内ステッパー & エディター行ジャンプ** | 長文内の複数ヒットを `1 / N` または `Alt+↑/↓` で順送りし、PDF の `Page 14` や構文色分けコードの `Line 86` バッジを表示。`Ctrl+Shift+Enter`（または行バッジクリック）で **Cursor / VS Code** の該当 `file:line` を直接起動 |
| 🪟 **マルチフォルダー管理 & デュアルテーマ** | 初回起動時の `Desktop / Documents / Downloads` ワンクリック選択、3 タブ `Ctrl+,` 設定での複数フォルダー管理、ウィンドウ位置・ピン留め状態の記憶、`Framed Sheet`（ライト）/ `Smoked Mica`（ダーク）テーマの即時切替 |
| 🛡️ **秘密情報ファイアウォール & アトミック再構築** | `.env*`（`.env.example` は許可）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate`、秘密鍵（`*.pem`、`*.key`、`id_rsa`）をインデックスから自動除外。OneDrive / iCloud / Synology のクラウドプレースホルダー保護、クラッシュ耐性の世代別再構築、`コピー → 検証 → 切り替え` による保存先移行に対応 |
| 🤖 **マルチモーダル記憶 & タイムライン MCP** | 読み取り専用 `stdio` MCP で `multi_search`（RRF `k=60`）、`recent_files`（`"30m"`/`"24h"`/`"7d"`）、アンカー読解 `preview` + `read_file_chunk`、3 つの組み込みプロンプト、および `AI / MCP` タブでのワンクリック設定を提供 |
| 🔒 **ローカルファースト & テレメトリゼロ** | インデックスはローカルディスクのみに保存。外部通信ゼロ、テレメトリゼロ、リリースごとの SHA-256 `checksums.txt` で検証可能 |

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="エラーコード ERR_TAX_403 をスクリーンショット内 OCR と PDF 本文から瞬時に検索する Dowse デモ">
  <br><sub><b>日常のスクリーンショット OCR + PDF 検索デモ</b> — チャットのエラー画面や請求書画像を OCR で即座に特定し、該当 PDF へすぐ移動</sub>
</p>

<p align="center">
  <img src="docs/screenshots/hero.png" alt="ライブ検索結果とシンタックスハイライト付きプレビューを表示する Dowse デスクトップオーバーレイ">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="拡大表示ボタンとハイライト付き OCR テキストドロワーを備えた Dowse 画像 OCR プレビュー">
      <br><sub><b>画像プレビュー &amp; OCR ドロワー</b> — 1%〜800% ズーム・パン対応ビューアーと一致 OCR 語のハイライト</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Framed Sheet / Smoked Mica テーマ切替、ホットキー、自動起動、言語、インデックス保存先設定を備えた Dowse 設定パネル">
      <br><sub><b>テーマ切替・設定 &amp; 保存先移行</b> — Framed Sheet / Smoked Mica テーマの即時切替、ホットキー変更、クラウド除外、保存先の安全移行</sub>
    </td>
  </tr>
</table>

---

## クイックスタート

### 1. Windows インストーラー（推奨）

[最新の GitHub Release](https://github.com/ltspace/dowse/releases/latest) から `dowse_*_x64-setup.exe`（`v1.4.0` は約 `15 MB`、`checksums.txt` で検証可能）をダウンロードして実行し、`Alt+\`` でオーバーレイを呼び出します。

インストーラーには **`dowse` CLI サイドカーも同梱されており、ユーザーの `PATH` へ自動的に追加される**ため、インストール直後から任意のターミナルで `dowse` と `dowse mcp` を実行できます。

> [!NOTE]
> 現在のインストーラーはコード署名されていないため、初回起動時に Windows SmartScreen の警告が表示される場合があります。**詳細情報** → **実行** をクリックして続行するか、各リリースに添付されている `checksums.txt` の SHA-256 ハッシュでファイルを検証してください。

### 2. Cargo 経由で CLI をインストール（Rust 1.89+）

Git リポジトリから最新の `v1.4.0` CLI を直接インストールできます：

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(注：`crates.io` では現在 `v0.10.0` が公開されています。`v1.4.0` の機能を利用する場合は Git またはローカルチェックアウトからインストールしてください。)*

### 3. CLI クイックリファレンス

```powershell
dowse index D:\docs                 # クラッシュ耐性のある世代別フルインデックス + OCR を構築
dowse add E:\projects               # フル再構築なしで別のルートを増分追加
dowse search 限流                    # 全文検索
dowse search '"精确短语"'            # 完全一致フレーズ検索
dowse status                        # インデックスパス、文書数、ルート、有効なルールを表示
dowse rules show                    # 除外ディレクトリ、追加拡張子、サイズ上限、skip-cloud を確認
dowse rules set --skip-cloud true   # 未ダウンロードのクラウドプレースホルダーをスキップ（既定: true）
dowse watch                         # フォアグラウンド監視 + バックグラウンド OCR パイプライン
dowse mcp                           # stdio 上で読み取り専用 MCP サーバーを起動
```

<details>
<summary><b>ソースからビルド（Rust 1.89+ と Node.js LTS が必要）</b></summary>

Tauri デスクトップアプリは `dowse` CLI を外部サイドカー（`crates/dowse-app/src-tauri/binaries/dowse-x86_64-pc-windows-msvc.exe`）として同梱するため、`npx tauri build` の前に必ず CLI バイナリをビルドして所定の位置へコピーしてください：

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# 1. CLI サイドカーをビルドし、Tauri の externalBin パスへコピー
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe

# 2. Tauri 2 + Svelte 5 オーバーレイのインストーラーをビルド
cd crates\dowse-app
npm install
npx tauri build
```

NSIS インストーラーは `target\release\bundle\nsis\` に出力されます。

</details>

---

## 検索構文

デスクトップオーバーレイ、CLI、MCP サーバーすべてで共通のクエリエンジンが動作します：

| 構文 | 動作 | 例 |
|---|---|---|
| スペース、`,`、`，` | 複数語の AND 検索（引用符内のカンマはリテラル扱い） | `quarterly budget`、`"dog", "cat"` |
| `"..."` | 完全一致フレーズ検索 | `"rate limiter"`、`"精确短语"` |
| `text:` / `content:` | 本文と画像 OCR テキストのみを検索（ファイル名のみの一致を除外） | `text:deadline`、`content:"dark mode"` |
| `path:` | トークン化されたパス検索（ファイル名または親フォルダー） | `path:reports`、`path:"my docs"` |
| `mtime:` | 更新日時フィルター（`>`、`>=`、`<`、`<=`、`YYYY-MM-DD` または `YYYY-MM` UTC） | `mtime:>2026-01-01`、`mtime:<=2026-07` |
| `size:` | ファイルサイズフィルター（`>`、`>=`、`<`、`<=`、`b`、`kb`、`mb`、`gb`） | `size:>10mb`、`size:<500kb` |
| `OR` / `-term` / `NOT` | 大文字 `OR` で論理和、`-term` または大文字 `NOT term` で除外 | `path:a foo OR path:b bar`、`proposal -draft` |
| `ext:` | 単一の拡張子で絞り込み | `deployment ext:md` |

## オーバーレイのショートカット

オーバーレイはウィンドウサイズ（接続中のモニター作業領域に安全にクランプ）、分割ペインの比率、直近 10 件の検索履歴（入力欄が空のときに表示）を記憶します。検索結果は 50 件ごとにページ分割され（`‹ 1 / N ›`）、行を右クリックするとエクスプローラー準拠のコンテキストメニューが開きます。

| ショートカット | 操作 |
|---|---|
| `Alt+\`` | オーバーレイの表示 / 非表示（設定で変更可能） |
| `F11`（または最大化ボタン / タイトルバー余白ダブルクリック） | ウィンドウの最大化 / 元のサイズに戻す |
| `↑` / `↓` | 結果の選択（先頭・末尾で 50 件ページ境界を跨いで移動） |
| `Alt+↑` / `Alt+↓` | 表示中ファイル内の複数一致箇所（`1 / N`）を順送り |
| `Enter` | ファイルを開く（または選択中の最近の検索を再実行） |
| `Ctrl+Shift+Enter`（または行バッジクリック） | **Cursor** または **VS Code** で該当 `file:line` を直接開く |
| `Ctrl+Enter` | エクスプローラーで場所を開く |
| `Ctrl+C` | フルパスをコピー |
| `Delete` | 最近の検索から選択中の項目を削除 |
| `Ctrl+P` / `Ctrl+S` | ファイル種別フィルター（`すべて` / `文書` / `コード` / `画像`） / 並べ替え順を切り替え |
| `Ctrl+D` | ウィンドウを最前面にピン留め / 解除 |
| `Ctrl+,` / `Ctrl+/` | 3 タブ設定（`一般` / `インデックスとルール` / `AI / MCP`） / ショートカット一覧を表示 |
| `Esc` | 画像拡大ビューアー / モーダル / メニューを閉じる、またはオーバーレイを非表示 |

---

## MCP サーバー

`dowse mcp` は `stdio` 経由で動作する**完全読み取り専用**の [Model Context Protocol](https://modelcontextprotocol.io) サーバーです。1 GB 級のローカル埋め込みモデルや素の `filesystem` MCP を使わずに、コード・Office・スキャン PDF・最新スクリーンショットを横断するマルチモーダル記憶とタイムラインを AI エージェントへ提供します。設定画面の `AI / MCP` タブからワンクリックでコピーでき、3 つの組み込みプロンプト（`inspect-latest-screenshot`、`weekly-work-digest`、`deep-doc-research`）を同梱しています。

**Claude Code & Codex（ワンライナー）：**

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

**Claude Desktop / Cursor / 汎用 MCP クライアント（`mcpServers` JSON）：**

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

| ツール | 用途 | 主な機能 |
|---|---|---|
| `multi_search` | RRF 並列類義語融合 | LLM が展開した 3〜8 個の類義クエリを `<10 ms` で並列実行し `RRF (k=60)` でランキング融合（ベクトルモデル不要） |
| `recent_files` | ゼロキーワードタイムライン | `"30m"` / `"24h"` / `"7d"` 以内の変更ファイルを `kind="image"`・`ext`・`path_prefix` で抽出し、OCR/本文抜粋をインライン返却 |
| `search` | 決定論的 BM25 検索 | `query`、`path_prefix`（厳密フォルダー境界）、複数 `ext`、`sort`（`relevance` / `mtime` / `size`）、`limit` / `offset`、`total_hits` |
| `preview` | アンカー付き文脈抜粋 | `«»` ハイライト付き一致ウィンドウと正確な PDF `page`、コード `line`、Unicode `char_offset` |
| `read_file_chunk` | スナップショットアンカー読解 | `offset_chars` + `max_chars`（`1..=8000`）で目標ページへ直接ジャンプ（不要なコンテキストトークンを約 90% 削減、未インデックス領域へはアクセス不可） |
| `index_status` | インデックス & 防御診断 | `num_docs`、`roots`、`disk_size_bytes`、`last_updated_unix_ms`、除外ルールおよび秘密情報ファイアウォール境界 |

---

## 対応フォーマットと制限事項

- **プレーンテキスト・設定・シェーダー & ソースコード（組み込み 75 種以上の拡張子 + 拡張子なし開発ファイル + `extra_text_exts`）**：`.svelte`、`.astro`、`.kt`、`.swift`、`.zig`、`.proto`、`.tf`、`.wgsl` を含む 78 種の拡張子と、`Dockerfile` / `Makefile` / `Justfile` などの拡張子なし開発ファイルに対応。文字コードは `chardetng` で自動判定（UTF-8 BOM およびレガシー中国語 **GBK** 文書を正確に処理）。
- **文書 & ノートブック**：
  - **PDF（`.pdf`）** — 埋め込みテキスト層をページ単位で抽出（正確な `Page N` を保持）し、テキスト層のない**画像のみのスキャン PDF**（押印契約書・請求書など、最大 **25 ページ/ファイル**）は `Windows.Data.Pdf` + `Windows.Media.Ocr` によりバックグラウンドで自動オフライン OCR 処理します（モデル肥大化 0 B）。
  - **Office Open XML（`.docx`、`.xlsx`、`.pptx`）** — zip ボム保護（単一エントリ 32 MB / アーカイブ全体 96 MB 上限）付きストリーミング XML 抽出に対応 *(旧バイナリ形式 `.doc` / `.xls` / `.ppt` および暗号化ファイルはスキップ)*。
  - **Jupyter Notebook（`.ipynb`）** — base64 画像出力ノイズを除外し、`code` と `markdown` セルのみをクリーンに抽出。
- **画像（オフライン OCR）**：`.png`、`.jpg`、`.jpeg`、`.webp`、`.bmp`（最大 `20 MB`）を `Windows.Media.Ocr` でローカル認識。
- **既定の保護ルール & 秘密情報ファイアウォール**：`node_modules`、`target`、`.git`、`.venv`、`__pycache__`、`.` で始まる隠しディレクトリ、`20 MB` 超のファイル、未ダウンロードのクラウドプレースホルダーを自動スキップし、`.env*`（`.env.example` は許可）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate`、秘密鍵（`*.pem`、`*.key`、`id_rsa`）のインデックス登録をブロックします。

---

## パフォーマンス指標

| 指標 | 実測値 | 計測条件 |
|---|---|---|
| **Windows インストーラー（`v1.4.0`）** | **約 15 MB**（`v1.3.0` 実測 `14.66 MiB`、同梱モデル `0 B`） | `dowse_*_x64-setup.exe`（デスクトップアプリ + CLI/MCP サイドカー同梱） |
| **対話検索 & MCP レイテンシ** | **語彙検索 `<15 ms`** · **RRF 融合 `<10 ms`** | ローカル Tantivy スナップショット上のインクリメンタル検索および `multi_search`（`RRF, k=60`） |
| **テキストインデックス構築（10,000 ファイル / 437.7 MB）** | **10.0–10.6 s** | 検証済み CLI ベースライン（`v0.7.0`、i7-13700K / 64 GB RAM） |
| **テキスト + OCR 構築（15,100 ファイル、画像 5,100 枚含む）** | **約 46.6 s**（単一パス） | 5,100 枚すべての OCR をインラインで完了（再スキャン不要） |
| **フルコーパス構築時のピーク作業セット** | **約 327 MB** | 15,100 文書のフルコーパス構築中に計測 |

> [!NOTE]
> 上記のコーパス計測値は、schema `v6`（決定論的なインクリメンタル候補抽出用フィールド）や世代別アトミック再構築、`v1.3.0` のインメモリ WinRT OCR ストリーム導入以前である `dowse v0.7.0` CLI ベースライン（2026-07-12、Intel Core i7-13700K / 64 GB RAM）での実測値です。

---

## プライバシー

インデックスと設定はローカル端末のみに保存されます（既定は `%LOCALAPPDATA%\dowse\data`、設定画面から任意のローカルフォルダーへ変更可能）。外部通信やテレメトリは一切なく、リソースモニターやファイアウォールで確認できます。各リリースには改ざん検証用の `checksums.txt`（SHA-256）が同梱されます。詳細は [PRIVACY.md](PRIVACY.md) を参照してください。

## 技術スタック

Rust (2024 edition) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba & pinyin · chardetng · Tauri 2 · Svelte 5 · `Windows.Data.Pdf` & `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## 貢献とライセンス

バグ報告、機能提案、コントリビューションを歓迎します — 詳しくは [CONTRIBUTING.md](CONTRIBUTING.md) をご覧ください。

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のデュアルライセンスから選択できます。

---

<p align="center">
  dowse が日々のファイル検索に役立ちましたら、GitHub での ⭐ や<a href="https://github.com/ltspace/dowse/issues">フィードバックの共有</a>をご検討ください。
</p>
