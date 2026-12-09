[English](README.md) | [简体中文](README.zh-CN.md) | 日本語 | [한국어](README.ko.md) | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse ロゴ">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  Windows 向けのオープンソース・ローカル全文検索。ファイル名、PDF / Office 文書、ソースコード、スクリーンショット内の文字を、ひとつのホットキーから検索できます。
</p>

<p align="center">
  <a href="https://lter.space/dowse/">公式サイト</a> ·
  <a href="https://github.com/ltspace/dowse/releases/latest">最新版をダウンロード</a>
</p>

![opencode ソースリポジトリをリアルタイム検索する Dowse デモ：コードプレビュー、画像 OCR と拡大ビューアー、設定画面](docs/screenshots/demo.gif)

## 特長

| | |
|---|---|
| 🔍 **ファイル名検索** | 入力と同時に高速検索 |
| 📄 **文書全文検索** | テキスト、Markdown、コード、PDF、Word、Excel、PowerPoint |
| 🖼️ **画像 OCR** | PNG / JPG / WebP / BMP 内の文字を Windows.Media.Ocr でオフライン認識 |
| 🈶 **中国語の単語分割** | jieba + BM25。trigram ではなく、GBK エンコーディングも自動検出 |
| ⚡ **増分インデックス** | 実行中のファイル監視と起動時の差分照合。未ダウンロードのクラウドプレースホルダーは既定でスキップ |
| 🤖 **MCP サーバー** | ローカル検索を stdio 経由で AI エージェントに提供 |
| 🚀 **NTFS 高速パス** | 管理者権限では MFT + USN Journal を利用し、利用できない場合は自動フォールバック |

データとインデックスは PC 内に保存されます（設定から別のローカルフォルダーへ安全に移行可能）。ネットワーク送信やテレメトリはありません。

## クイックスタート

[最新リリース](https://github.com/ltspace/dowse/releases/latest)から `dowse-app_*_x64-setup.exe` をダウンロードして実行し、`Alt+\`` で検索ウィンドウを呼び出します。

インストーラーは未署名です。Windows SmartScreen が表示された場合は、**詳細情報** → **実行**を選択してください。

ソースからビルドする場合：

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# CLI
cargo run -p dowse -- index D:\docs
cargo run -p dowse -- search keyword

# Tauri オーバーレイ
cd crates/dowse-app
npm install
cargo tauri build
```

## オーバーレイ操作

- `Alt+\``：表示 / 非表示
- `F11`（または右上ボタン / タイトルバー余白のダブルクリック）：最大化 / 元のサイズに戻す
- `↑` / `↓`：結果を選択、ページ端では前後のページへ移動
- `Enter`：ファイルを開く
- `Ctrl+Enter`：エクスプローラーで表示
- `Ctrl+C`：パスをコピー
- `Esc`：非表示（拡大画像ビューアー表示中はプレビューへ戻る）
- `Ctrl+P`：ファイル種類の絞り込み
- `Ctrl+S`：並べ替え
- `Ctrl+D`：ウィンドウをピン留め（フォーカスが外れても閉じない）
- `Ctrl+/`：ショートカット一覧
- `Ctrl+,`：設定（ショートカット、自動起動、言語、インデックス保存先の移行、クラウドプレースホルダー除外などのルール）

検索結果は 50 件ずつ表示されます（複数ページ時のみ控えめな `‹ 1 / N ›` を表示）。ウィンドウの自由リサイズ（サイズ記憶）と結果・プレビュー境界のドラッグ調整、画像プレビューの拡大ビューアー（ズーム / ドラッグ移動）と折りたたみ式 OCR テキスト表示、カンマ区切り多タグ AND や `text:` / `content:` 本文限定検索にも対応しています。

## MCP サーバー

`dowse mcp` はローカルインデックスを読み取るだけの MCP サーバーを stdio で起動します。

```text
claude mcp add --scope user dowse -- dowse mcp
```

`search`、`preview`、`read_file_chunk`、`index_status` の 4 ツールを提供します。`search` は `limit` / `offset` ページング、合計件数、拡張子フィルター、並べ替えに対応し、`read_file_chunk` はインデックス済み本文だけを上限付きで分割取得します。

## 技術スタック

Rust · tantivy · jieba · Tauri 2 · Svelte 5 · Windows.Media.Ocr · Win32 (MFT / USN Journal)

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のデュアルライセンスです。
