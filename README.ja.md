[English](README.md) | [简体中文](README.zh-CN.md) | 日本語 | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse ロゴ">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Windows 向けのローカル全文 &amp; スクリーンショット OCR 検索 — 15 MB・完全オフライン・ホットキーひとつで即座に呼び出し。</strong><br>
  ファイル名、PDF / Office 文書、ソースコード、スクリーンショット内の文字をミリ秒単位で検索し、読み取り専用の MCP サーバーとして AI エージェントにも連携できます。
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>v1.3.0 をダウンロード</strong></a> ·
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
| ファイル名・高速検索 | ✓ | ✓（最速の MFT ファイル名インデックス） | ✓ | ✓ | ✓ |
| 永続的な文書全文インデックス | ✓（ディスク上の Tantivy BM25） | 1.4: オンデマンド · 1.5α: オプトインのメモリ内（推奨 ~1 GB 範囲） | ✓（幅広い形式） | インデックス対象フォルダーと IFilter に依存 | ✓（Java / C+SQLite または ES） |
| オフライン画像 / スクリーンショット OCR | ✓（内蔵 `Windows.Media.Ocr`・追加パック不要） | ✗（ネイティブ OCR なし） | 別ビルドの OCR 版 | OS / バージョン依存 | DocFetcher: ✗ · sist2: 任意で Tesseract |
| 中国語分かち書き & GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | —（リテラル / 部分一致） | ✓ | 限定的 | DocFetcher: 限定的 · sist2: trigram |
| グローバルホットキー浮動ウィンドウ | ✓（`Alt+\`` + 拡大 / OCR ビューアー） | ✓ | ✗（通常ウィンドウ） | ✓（`Win` キー） | ✗（Java ウィンドウ / Web UI） |
| 内蔵 AI MCP サーバー + CLI | ✓（`dowse mcp` + `PATH` に CLI 同梱） | CLI（`es`）、内蔵 MCP なし | ✗ | ✗ | sist2: CLI/Web のみ、MCP なし |
| クラウドプレースホルダー保護 | ✓（OneDrive / iCloud プレースホルダーを既定で除外） | メタデータのみで安全 | 設定に依存 | OS 管理 | ✗（クラウドファイルを実体化する可能性あり） |
| Windows フットプリント | ✓（Rust + Tauri 2、`14.66 MiB`） | ✓（超軽量 C/C++） | OCR パック込みで大容量 | OS 標準搭載 | Java VM / Linux 主体（Web UI または Docker） |

**他ツールとの併用・使い分け：**

- **ランチャー（`Listary`、`Flow Launcher`、`Raycast for Windows`）を補完**：ランチャーはアプリ起動、クリップボード履歴、プラグイン連携に優れていますが、永続的なディスク上の全文 + 画像 OCR インデックスではなく、ファイル名や Windows Search、手動の範囲指定 OCR に依存します。
- **ローカル RAG / MCP 専用スタック（`ripgrep-all`、Python / ベクトル MCP）より軽量で決定的**：`rga` は永続インデックスを持たず PDF を都度スキャンし、ベクトル / RAG スタックは GB 級のモデルや Python / Ollama ランタイムを必要とします。`dowse` は人間（`Alt+\``）と AI エージェント（`dowse mcp`）の双方に共有できる `14.66 MiB` の単一ネイティブインデックスを提供します。

---

## 主な機能

| | |
|---|---|
| 🔍 **高速ファイル名・インクリメンタル検索** | 前方一致と CJK 文字リコールに加え、BM25 関連度ランキングで入力と同時に即座に結果を表示 |
| 📄 **文書・ソースコード全文検索** | プレーンテキスト、Markdown、37 種の組み込みテキスト / コード形式（拡張子追加可）、PDF、DOCX、XLSX、PPTX に対応 |
| 🖼️ **オフライン OCR & 拡大ビューアー** | `Windows.Media.Ocr` により PNG / JPG / WebP / BMP の文字をローカル抽出。1%〜800% ズーム・パン対応の拡大ビューアーと一致語ハイライト付き OCR ドロワーを内蔵 |
| 🈶 **中国語分かち書き & GBK 対応** | trigram ではなく `jieba` 分かち書き + BM25 ランキングを採用。`chardetng` によるレガシー GBK エンコーディング自動判定にも対応 |
| ⚡ **増分・クラウド安全なインデックス** | リアルタイムのファイル監視と起動時の `mtime` / サイズ照合、管理者権限での NTFS MFT / USN Journal 高速パスに加え、OneDrive / iCloud / Synology Drive のクラウド専用プレースホルダーを既定でスキップ |
| 🛡️ **クラッシュ耐性再構築 & 保存先移行** | フル再構築は独立した世代ディレクトリで構築・検証してからアトミックに切り替え。設定画面から安全に保存先を移行（コピー → 検証 → 切り替え）し、デスクトップ・CLI・MCP 間で自動同期 |
| 🤖 **読み取り専用 MCP サーバー** | 書き込み競合なしで `stdio` 経由の `search`、`preview`、`read_file_chunk`、`index_status` を AI エージェントへ提供 |
| 🔒 **ローカルファースト & テレメトリゼロ** | インデックスはローカルディスクのみに保存。通信ゼロ、テレメトリゼロ、リリースごとの SHA-256 チェックサムで検証可能 |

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

[最新の GitHub Release](https://github.com/ltspace/dowse/releases/latest) から `dowse_*_x64-setup.exe`（`v1.3.0` は `14.66 MiB`、`checksums.txt` で検証可能）をダウンロードして実行し、`Alt+\`` でオーバーレイを呼び出します。

インストーラーには **`dowse` CLI サイドカーも同梱されており、ユーザーの `PATH` へ自動的に追加される**ため、インストール直後から任意のターミナルで `dowse` と `dowse mcp` を実行できます。

> [!NOTE]
> 現在のインストーラーはコード署名されていないため、初回起動時に Windows SmartScreen の警告が表示される場合があります。**詳細情報** → **実行** をクリックして続行するか、各リリースに添付されている `checksums.txt` の SHA-256 ハッシュでファイルを検証してください。

### 2. Cargo 経由で CLI をインストール（Rust 1.89+）

Git リポジトリから最新の `v1.3.0` CLI を直接インストールできます：

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(注：`crates.io` では現在 `v0.10.0` が公開されています。`v1.3.0` の機能を利用する場合は Git またはローカルチェックアウトからインストールしてください。)*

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
| `Enter` | ファイルを開く（または選択中の最近の検索を再実行） |
| `Ctrl+Enter` | エクスプローラーで場所を開く |
| `Ctrl+C` | フルパスをコピー |
| `Delete` | 最近の検索から選択中の項目を削除 |
| `Ctrl+P` / `Ctrl+S` | ファイル種別フィルター（`すべて` / `文書` / `コード` / `画像`） / 並べ替え順を切り替え |
| `Ctrl+D` | 現在のセッション中ウィンドウをピン留め / 解除 |
| `Ctrl+,` / `Ctrl+/` | 設定（一般・インデックスルール） / ショートカット一覧を表示 |
| `Esc` | 画像拡大ビューアー / モーダル / メニューを閉じる、またはオーバーレイを非表示 |

---

## MCP サーバー

`dowse mcp` は `stdio` 経由で動作する**完全読み取り専用**の [Model Context Protocol](https://modelcontextprotocol.io) サーバーです。呼び出しごとにアクティブ世代のリーダーを再読み込みし、設定された `storage_dir`（`config.json` または `DOWSE_INDEX_DIR`）を動的に参照するため、デスクトップアプリや `dowse watch` と同時に動かしても書き込み競合が発生しません。

**Claude Code（ワンライナー）：**

```powershell
claude mcp add --scope user dowse -- dowse mcp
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
| `search` | ローカルインデックスを検索 | `query`、`limit`（`1..=100`）、`offset`（`<= 10000`）、カンマ区切りの `ext`、`sort`（`relevance` / `mtime` / `size`）、`total_hits` |
| `preview` | 文脈抜粋とメタデータ取得 | `«»` ハイライト付きの約 1,500 文字抜粋、バイトサイズ、`mtime_unix_ms`、`kind` |
| `read_file_chunk` | スナップショットのページ分割取得 | `offset_chars` + `max_chars`（`1..=8000`）でインデックス済みスナップショットからのみ読み取り（任意のディスクパスは直接開かない） |
| `index_status` | インデックス状態の診断 | `num_docs`、`roots`、`disk_size_bytes`、`last_updated_unix_ms`、有効なルール |

---

## 対応フォーマットと制限事項

- **プレーンテキスト & ソースコード（組み込み 37 拡張子 + `extra_text_exts`）**：`txt`, `md`, `markdown`, `log`, `csv`, `tsv`, `json`, `toml`, `yaml`, `yml`, `ini`, `cfg`, `conf`, `xml`, `html`, `htm`, `sql`, `sh`, `ps1`, `bat`, `rs`, `py`, `go`, `java`, `js`, `ts`, `jsx`, `tsx`, `c`, `h`, `cpp`, `hpp`, `cs`, `rb`, `php`, `lua`, `vue`。文字コードは `chardetng` で自動判定されます（UTF-8 BOM およびレガシー中国語 **GBK** 文書を正確に処理）。
- **文書ファイル**：
  - **PDF（`.pdf`）** — `pdf-extract` により埋め込みテキスト層を抽出します *(画像のみのスキャン PDF のページ単位 OCR には非対応)*。
  - **Office Open XML（`.docx`、`.xlsx`、`.pptx`）** — ストリーミング XML 抽出に対応 *(旧バイナリ形式 `.doc` / `.xls` / `.ppt` およびパスワード保護・暗号化ファイルには非対応)*。
- **画像（オフライン OCR）**：`.png`、`.jpg`、`.jpeg`、`.webp`、`.bmp`（1 ファイル最大 `20 MB`）を `Windows.Media.Ocr`（`TryCreateFromUserProfileLanguages`）でローカル認識します。`zh-Hans` 言語パックがあれば中国語・英語混在スクリーンショットもオフラインで認識できます。
- **既定の保護ルール**：`node_modules`、`target`、`.git`、`.venv`、`__pycache__`、`.` で始まる隠しディレクトリ、`20 MB` 超のファイル（設定変更可）、および未ダウンロードのクラウドプレースホルダー（OneDrive / iCloud / Synology Drive）を自動的にスキップします。

---

## パフォーマンス指標

| 指標 | 実測値 | 計測条件 |
|---|---|---|
| **Windows インストーラー（`v1.3.0`）** | **14.66 MiB**（`15,374,023` バイト） | 公開済み `dowse_1.3.0_x64-setup.exe`（デスクトップアプリ + CLI/MCP サイドカー同梱） |
| **テキストインデックス構築（10,000 ファイル / 437.7 MB）** | **10.0–10.6 s** | 検証済み CLI ベースライン（`v0.7.0`、i7-13700K / 64 GB RAM） |
| **テキスト + OCR 構築（15,100 ファイル、画像 5,100 枚含む）** | **約 46.6 s**（単一パス） | 5,100 枚すべての OCR をインラインで完了（再スキャン不要） |
| **検索レイテンシ（15,100 文書インデックス）** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | 単語、中国語/英語フレーズ、複数語 AND、`ext:`、0 件ヒットの各種クエリ |
| **フルコーパス構築時のピーク作業セット** | **約 327 MB** | 15,100 文書のフルコーパス構築中に計測 |

> [!NOTE]
> 上記のコーパス計測値は、schema `v6`（決定論的なインクリメンタル候補抽出用フィールド）や世代別アトミック再構築、`v1.3.0` のインメモリ WinRT OCR ストリーム導入以前である `dowse v0.7.0` CLI ベースライン（2026-07-12、Intel Core i7-13700K / 64 GB RAM）での実測値です。

---

## プライバシー

インデックスと設定はローカル端末のみに保存されます（既定は `%LOCALAPPDATA%\dowse\data`、設定画面から任意のローカルフォルダーへ変更可能）。外部通信やテレメトリは一切なく、リソースモニターやファイアウォールで確認できます。各リリースには改ざん検証用の `checksums.txt`（SHA-256）が同梱されます。詳細は [PRIVACY.md](PRIVACY.md) を参照してください。

## 技術スタック

Rust (2024 edition) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba · chardetng · Tauri 2 · Svelte 5 · `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## 貢献とライセンス

バグ報告、機能提案、コントリビューションを歓迎します — 詳しくは [CONTRIBUTING.md](CONTRIBUTING.md) をご覧ください。

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のデュアルライセンスから選択できます。

---

<p align="center">
  dowse が日々のファイル検索に役立ちましたら、GitHub での ⭐ や<a href="https://github.com/ltspace/dowse/issues">フィードバックの共有</a>をご検討ください。
</p>
