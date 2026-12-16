[English](../../README.md) | [简体中文](README.zh-CN.md) | 日本語 | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="../../crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse ロゴ">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>PDF・スキャン契約書・コード・スクリーンショットの中身をファイル名と同じ速さで検索 — 約 15 MB・完全オフライン・あなたと AI エージェントのために。</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>v1.4.0 をダウンロード (~15 MB)</strong></a> ·
  <a href="https://lter.space/dowse/en/">公式サイト</a> ·
  <a href="https://lter.space/dowse/en/guide/">ユーザーガイド</a> ·
  <a href="#30-秒クイックスタート">MCP 連携</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="最新リリース"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="総ダウンロード数"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub stars"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI ステータス"></a>
  <a href="#プライバシーとライセンス"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="ライセンス"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="プラットフォーム: Windows">
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP サーバースコア"></a>
</p>

<p align="center">
  <img src="../screenshots/demo.gif" alt="Dowse ライブデモ：入力即検索、コード構文色分けプレビュー、画像 OCR 拡大ビューアー、設定画面">
</p>

---

## 30 秒クイックスタート

### デスクトップアプリ（いつでも `Alt+\``）

1. **[最新リリース](https://github.com/ltspace/dowse/releases/latest)** から `dowse_*_x64-setup.exe`（約 `15 MB`）をダウンロードして実行します。
2. **`Alt+\``** でオーバーレイを呼び出し、**Desktop / Documents / Downloads**（または任意のフォルダー）をワンクリックでインデックス登録します。
3. **`dowse` CLI と `dowse mcp` サーバーも同梱され、ユーザーの `PATH` へ自動追加**されるため、そのままターミナルや AI クライアントから呼び出せます。

> [!NOTE]
> インストーラーは現在コード署名されていないため、初回起動時に Windows SmartScreen が表示された場合は **詳細情報 → 実行** を選択してください（各リリースの `checksums.txt` で SHA-256 を検証できます）。

### AI エージェントを 1 コマンドで接続（`dowse mcp`）

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

<details>
<summary><b>Cursor / Claude Desktop JSON · Cargo インストール · ソースからビルド</b></summary>

**Cursor / Claude Desktop（`mcpServers` JSON）：**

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

**Cargo 経由で CLI をインストール（Rust 1.89+）：**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(注：`crates.io` は現在 `v0.10.0` です。`v1.4.0` 以降の機能には Git からのインストールをご利用ください。)*

**ソースからビルド（Rust 1.89+ & Node.js LTS）：**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## なぜ Dowse？ランチャーやローカル RAG にできない 3 つのこと

### 1. 約 15 MB・追加モデル 0 B でスクリーンショットとスキャン PDF をオフライン OCR

日付名だけのエラー画面スクショや、テキスト層のない押印済み PDF 契約書も検索可能。Windows 標準の `Windows.Data.Pdf` と `Windows.Media.Ocr` をバックグラウンドで連携し（1 ファイル最大 25 ページ）、**1 GB のモデルダウンロードも Copilot+ NPU もクラウド送信も不要**です。

<p align="center">
  <img src="../screenshots/demo-ocr-pdf.gif" alt="スクリーンショット内エラーコード ERR_TAX_403 を OCR 検索し該当 PDF 規定へ移動するデモ">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../screenshots/ocr-preview.png" alt="画像 OCR プレビュー、1%-800% 拡大ビューアー、ハイライト付き OCR ドロワー">
      <br><sub><b>1%–800% ズームビューアー &amp; OCR ドロワー</b> — 細かい文字も拡大確認してそのままコピー</sub>
    </td>
    <td width="50%" align="center">
      <img src="../screenshots/settings.png" alt="3 タブ構成の Dowse 設定パネル">
      <br><sub><b>3 タブ設定（<code>Ctrl+,</code>）</b> — テーマ即時切替・エディター選択・マルチフォルダー &amp; MCP</sub>
    </td>
  </tr>
</table>

### 2. `Alt+\`` で `<15 ms` 全文検索、お好みのエディターの該当行へ直行

中国語ピンインファイル名・CJK・GBK エンコーディングを自動判別し、長文内の複数一致箇所を `Alt+↑/↓` で順送り。PDF の `Page N` や構文色分けされた `Line N` バッジから **`Ctrl+Shift+Enter`** 一発で **VS Code / Antigravity IDE / Cursor / Windsurf / Trae / Zed / Sublime Text / Notepad++ / JetBrains IDE / カスタムアプリ** の `file:line` を開きます。

`.gitignore` / `.dowseignore` の尊重、肥大化した CSV・ログの **先頭 32 KB のみインデックス化**、クラウドプレースホルダー除外、4 種の内蔵 JSON プリセット、`dowse inspect` 事前見積もりで開発ワークスペースも肥大化させません。

<p align="center">
  <img src="../screenshots/hero.png" alt="ライブ検索結果、構文ハイライト付きプレビュー、一致ステッパー、行ジャンプバッジを示す Dowse オーバーレイ">
</p>

### 3. AI エージェントのためのローカルマルチモーダル記憶 — 1 GB モデルも秘密情報漏洩もなし

1 GB 級のローカル埋め込みモデルも、トークンを浪費する盲目的なディスク `grep` も不要です。`dowse mcp` を繋げば、AI にこんな指示がそのまま通ります：

- *「さっき撮ったエラーのスクショを直して」*（`3.25 ms` `recent_files` タイムライン + インライン OCR）
- *「レート制限に関する PDF 仕様書と実装コードを探して」*（`<10 ms` RRF `multi_search` + `first_line`/`first_page` & `char_offset` アンカー読解）
- *「今週編集したドキュメントから週報の下書きを作って」*（内蔵 `weekly-work-digest` プロンプト）

**実環境 AI エージェント検索ベンチマーク** *（26 リポジトリ · 9,911 文書 · 96.2 MB インデックス · `dowse mcp` stdio ウォーム計測中央値）*：

| エージェント作業 | Dowse なし（PowerShell / `grep`） | `dowse mcp` あり | 効果 |
|---|---|---|---|
| **単一リポジトリ検索** *（Rust+Node 1 件）* | `25,932 ms`（除外付き `Get-ChildItem -Recurse`；素の走査は最初のファイル前で `23.2 s` 停止） | **`5.76 ms`** *（全 26 リポジトリを一括検索 · `1,740 B` / 約 394 tok；コールド CLI `88.6 ms`）* | **約 4,500 倍高速** |
| **25–26 リポジトリ横断検索** | `4,789 ms`（`git grep` ループ · 未整列の生行 `3,857 B` · 未追跡/文書は対象外） | **`5.76 ms`** *（MCP 1 回 · BM25 Top 5 + `first_line` · `1,740 B`）* | **約 830 倍高速 · コンテキスト半減以下** |
| **多言語・類義語検索** *（3 クエリ並列）* | `3+` 回のツール呼び出し + 手動重複排除 | **`76.13 ms`** *（`multi_search` RRF 1 回 · `2,178 B` / 約 502 tok）* | **3+ ラウンドを 1 回に圧縮** |
| **圧縮 PDF 本文の検索** | `28.1 ms` · **0 件** *（grep は PDF ストリームを認識不可）* | **`3.48 ms`** *（`first_page: 1` + 抜粋 · `565 B` / 約 105 tok）* | **0 件 → 即座にページ特定** |
| **スクリーンショット 230 枚** *（261 MB）* | `14,713 ms` · **0 件** *（視覚モデル送信なら ~200k+ トークン）* | **`4.63 ms`** *（オフライン OCR 抜粋 · `810 B` / 約 138 tok · 送信 0）* | **約 3,170 倍高速 · トークン 99.9%+ 削減** |

> PowerShell の再帰フリーズを根絶し、`first_line` / `first_page` アンカーで無駄なコンテキスト消費を抑え、PDF と画像の盲点を完全オフラインで可視化します。

**完全読み取り専用 & 多層防御：** `read_file_chunk` はインデックス済みスナップショットのみを参照し、インデックス時の**秘密情報ファイアウォール**が `.env*`（`.env.example` は許可）、`.ssh`、`.aws`、`.kube`、`.npmrc`、`terraform.tfstate`、秘密鍵（`*.pem`、`*.key`、`id_rsa`）を自動ブロックします。

---

## 一目でわかる比較

| 比較軸 | dowse | Everything | Windows Search | ローカル RAG / 生 grep |
|---|---|---|---|---|
| **オープンソース & ゼロ計測** | ✅ `MIT / Apache-2.0` | ❌ クローズド | ❌ OS 標準 | ✅ 手法による |
| **永続的な文書全文インデックス** | ✅ Tantivy BM25 (`<15 ms`) | ⚠️ 1.4 都度 / 1.5α メモリ | ⚠️ IFilter 依存 | ⚠️ 低速または数 GB モデル |
| **画像 & スキャン PDF オフライン OCR** | ✅ WinRT 標準 (`0 B` 追加) | ❌ 非対応 | ❌ ほぼ非対応 | ❌ 別途 OCR 環境が必要 |
| **ホットキー浮動 UI & 行ジャンプ** | ✅ `Alt+\`` + 任意エディター | ⚠️ ファイル名のみ | ⚠️ `Win` キー検索 | ❌ CLI / API のみ |
| **AI MCP & 秘密情報ファイアウォール** | ✅ 6 ツール RRF + `.env*` 遮断 | ❌ `es` CLI のみ | ❌ なし | ❌ 秘密漏洩 / GPU 負荷 |
| **サイズ・フットプリント** | ✅ **約 15 MB** | ✅ 超軽量 | ✅ OS 同梱 | ❌ 1 GB 以上のモデル |

---

## リファレンス（クリックで展開）

<details>
<summary><b>ショートカット一覧 &amp; 検索構文</b></summary>

| ショートカット | 操作 |
|---|---|
| `Alt+\`` | オーバーレイの表示 / 非表示（設定で変更可） |
| `Ctrl+Shift+Enter`（または行バッジクリック） | 設定で選んだエディターの `file:line` を直接開く |
| `Alt+↑` / `Alt+↓` | ファイル内の複数一致箇所（`1 / N`）を順送り |
| `↑` / `↓` / `Enter` | 選択（50 件ページ境界を自動横断） / 既定アプリで開く |
| `Ctrl+Enter` / `Ctrl+C` | エクスプローラーで開く / フルパスをコピー |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | 種別フィルター（`すべて`/`文書`/`コード`/`画像`） / 並び替え / ピン留め |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | 最大化 / 設定 / ショートカット一覧 / 閉じる・隠す |

**クエリ構文（UI・CLI・MCP 共通）：**

| 構文 | 動作 | 例 |
|---|---|---|
| スペース、`,`、`，` | AND 検索（引用符内のカンマはリテラル扱い） | `quarterly budget`, `"dog", "cat"` |
| `"..."` | 完全一致フレーズ | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | 本文と OCR テキストのみ対象 | `text:deadline`, `content:"dark mode"` |
| `path:` / `ext:` | パス絞り込み / 拡張子フィルター | `path:reports ext:md` |
| `mtime:` / `size:` | 更新日時・サイズ絞り込み（`b`/`kb`/`mb`/`gb`） | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-term` / `NOT` | 大文字 `OR`（和集合） / 語句の除外 | `a OR b`, `proposal -draft` |
| 中国語ピンイン | ファイル名のフルピンイン・頭文字検索 | `bxgf`, `baoxiao`, `yinhang` |

</details>

<details>
<summary><b>CLI リファレンス、プリセット &amp; 対応フォーマット</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # 事前診断：内容を読まず規模と肥大ファイルを予測
dowse add E:\projects --gitignore true --ocr false  # ルート別 .gitignore / OCR 指定で増分追加
dowse index D:\docs                                 # クラッシュ安全な世代別インデックス構築 + OCR
dowse roots list                                    # 登録済みルート別の .gitignore / OCR 設定確認・変更
dowse rules preset list                             # code-workspace / docs-archive / hybrid / minimal-clean
dowse rules preset apply code-workspace             # 内蔵プリセット適用、JSON のエクスポート/インポート
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse search 'text:限流 ext:md,rs'                   # CLI から検索
dowse status                                        # パス・文書数・ルート・適用中ルールを確認
dowse watch                                         # フォアグラウンド監視 + バックグラウンド OCR
dowse mcp                                           # 読み取り専用 stdio MCP サーバーを起動
```

- **対応フォーマット**：PDF（埋め込みテキスト + 最大 25 ページのスキャン OCR）、Office Open XML（`docx` / `xlsx` / `pptx`、zip ボム上限 32 MB/96 MB）、`.ipynb` セル（base64 画像除外）、78 種のコード/シェーダー/設定拡張子、`Dockerfile`/`Makefile`/`Justfile`、`chardetng` による UTF-8 BOM / **GBK** 自動判別、PNG/JPG/WebP/BMP オフライン OCR。
- **既定の保護**：`.git`、`node_modules`、`target`、`.venv`、`__pycache__`、`.gitignore`/`.dowseignore` 一致項目、`exclude_exts`、上限超過テキスト（既定で先頭 32 KB のみ索引）、クラウドプレースホルダー、`.env*`/秘密鍵を自動除外。

</details>

<details>
<summary><b>MCP 6 ツール詳細 &amp; パフォーマンス指標</b></summary>

| ツール | 用途 | 主な機能 |
|---|---|---|
| `multi_search` | 並列類義語検索 | `<10 ms` で 1〜10 クエリを RRF（`k=60`）融合、`exclude_ext`/`exclude_path`、`first_line`/`first_page` 対応 |
| `recent_files` | 無キーワードタイムライン | `"30m"`/`"24h"`/`"7d"` の変更一覧、`kind="image"`/`"text"`、OCR/本文抜粋付き |
| `search` | 決定論的 BM25 | `path_prefix`、`exclude_path`、`ext`/`exclude_ext`、並び替え、`first_line`/`first_page` |
| `preview` | アンカー付き文脈抜粋 | `«»` ハイライト窓と PDF `page`・コード `line`・`char_offset` |
| `read_file_chunk` | スナップショット読解 | `offset_chars` + `max_chars`（`1..=8000`）でインデックス済み本文のみ取得 |
| `index_status` | 診断情報 | 文書数、登録ルート、ディスク容量、有効ルール一覧 |

組み込みプロンプト（`Ctrl+,` → `AI / MCP`）：`inspect-latest-screenshot`、`weekly-work-digest`、`deep-doc-research`。

| 指標 | 実測値 | 備考 |
|---|---|---|
| **Windows インストーラー（`v1.4.0`）** | **約 15 MB**（同梱モデル `0 B`） | NSIS（アプリ本体 + CLI/MCP 同梱） |
| **対話検索 & MCP レイテンシ** | **語彙 `<15 ms`** · **RRF `<10 ms`** | ローカル Tantivy スナップショット（`k=60`） |
| **CLI テキスト構築（10,000 件 / 437.7 MB）** | **10.0–10.6 s** | `v0.7.0` ベースライン（i7-13700K / 64 GB） |
| **CLI テキスト + OCR（15,100 件・画像 5,100 枚）** | **約 46.6 s**（ピーク **~327 MB**） | schema `v6`・世代別再構築前の単一パス計測 |

</details>

---

## プライバシーとライセンス

インデックスと設定は端末内（既定 `%LOCALAPPDATA%\dowse\data`、設定から別ドライブへ安全移行可）のみに保存され、通信やテレメトリは一切ありません。詳細は [PRIVACY.md](../PRIVACY.md) をご覧ください。

コントリビュート歓迎（[CONTRIBUTING.md](../../.github/CONTRIBUTING.md)）。[MIT](../../LICENSE-MIT) または [Apache-2.0](../../LICENSE-APACHE) のデュアルライセンスです。

---

<p align="center">
  dowse がお役に立てば、GitHub での ⭐ や <a href="https://github.com/ltspace/dowse/issues">フィードバック</a> をお待ちしています。
</p>
