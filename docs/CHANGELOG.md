# Changelog

All notable changes to dowse are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.0.0/), and the project adheres
to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **More programming languages**: Source files in Perl (`pl`, `pm`, `t`, `pod`, `xs`), PowerBuilder (`sru`, `srw`, `srd`…), Pascal, Visual Basic, F#, Haskell, OCaml, Elixir, Erlang, Clojure, Lisp, Julia, Fortran, Ada, COBOL, Tcl, assembly, Verilog and others are now indexed, along with more extensions for C++, Python, Ruby, PHP, shells, templates and project files. They appear under the **Code** filter. Folders already indexed are completed by the next full sync, which the app runs at startup; run `dowse roots reconcile` if dowse runs as administrator. To leave a language out, add its extensions to the excluded extensions.
- **Video and audio files in search**: Videos (`mp4`, `mkv`, `webm`…) and audio files (`mp3`, `flac`, `opus`…) can now be found by file name and by the names of their two closest folders. Their contents are not read, so there is no size limit. The app has new **Videos** and **Audio** filters, and MCP `recent_files` accepts `kind="video"` / `"audio"`. No rebuild is needed: existing folders are completed by the next full sync, which the app runs at startup; run `dowse roots reconcile` if dowse runs as administrator. To leave these files out, add their extensions to the excluded extensions.
- **Subtitles inside videos**: Text subtitles embedded in `mkv`, `webm`, `mp4`, `m4v` and `mov` files (SubRip, ASS/SSA, WebVTT, `mov_text`; every language in the file) can now be searched. This is off by default and set per folder: use the **Media** button in the app's folder list, or `dowse roots set <dir> --media-text true --reconcile`. ffmpeg is not needed. Some MKV files have no subtitle index and must be scanned, which can be slow on a hard disk drive; dowse stops after 30 seconds per file and keeps what it has read. Image-based subtitles (PGS, VobSub) and separate subtitle files are not read.
- **MP3 tags**: The same **Media** option also makes the title, artists, album, composer, lyricist, genre and lyrics stored in `mp3` files searchable. Only the tag is read, not the audio or the cover.

### Fixed

- **Faster OCR of small images**: dowse notes which images are being recognized, so that one that crashes it is not retried forever. It waited for the disk each time that note changed, twice per image, while the other OCR threads waited too. It no longer waits: the note still survives a crash of dowse, but may be lost in a power cut. Recognizing 1,500 icons took 8.4 seconds instead of 16.
- **File type filters no longer change the order of results**: With a filter covering several extensions, such as **Docs** or `--ext md,txt`, files with the rarest extension were moved to the top, however weak the match. The filter now only selects files.
- **Faster indexing and searches**: Splitting text into words looked up the writing system of every character, even in text without Chinese, Japanese or Korean. Indexing source code now takes about 45% less time, and searches that find large files are 3 to 5 times faster. Results are the same.

## [1.6.0] - 2027-01-02

### Added

- **Files are read in parallel (#132)**: Indexing and folder syncs now read several files at once instead of one by one. By default dowse uses a quarter of the CPU's threads, up to 8, and at most 2 on a hard disk drive. Change it in the app's settings or with `dowse rules set --read-threads 4` (`0` is automatic, `1` reads files one by one); the setting also controls how many folders are listed at once. Files read ahead are limited to about 64 MB to keep memory use steady. Thanks to `@xlat`!
- **Progress in the CLI (#137)**: `inspect`, `index`, `add`, `roots reconcile`, `roots rebuild`, `roots set --reconcile`, `roots remove` and OCR now show a live line with the count, percentage, elapsed and remaining time and current file. It is only drawn in a terminal, on stderr. When output is redirected, dowse prints a plain line every 1,000 files instead, now for syncs too; `--json` is unaffected. When the CLI stops OCR at its 60-second limit, it now says how many images are left. Thanks to `@xlat`!
- **Folder syncs are visible in the app (#141)**: While dowse compares and updates a folder, the window and the tray icon tooltip now show which folder it is and how far it got. The log records when each sync starts and ends. Thanks to `@xlat`!
- **Long syncs save as they go (#141)**: While syncing folders, dowse now saves its progress every 5 minutes instead of only at the end, so a crash or power cut loses a few minutes of work at most. Change the interval in the app's settings or with `dowse rules set --save-every-min 10` (`0` saves only at the end). `dowse index`, `dowse add` and `dowse roots rebuild` still save once, at the end. Thanks to `@xlat`!
- **Drive letter changes are followed (#139)**: When a USB drive comes back under another letter, its folders move to the new letter in the index: paths, folder options and recognized pictures. Files are not read again and OCR is not repeated. This happens within 15 seconds while dowse is running, at startup, and with `dowse roots reconcile`, `dowse roots rebuild` and `dowse add`. If the new path already belongs to another registered folder, nothing is changed and the log says so. Thanks to `@xlat`!
- **Unplugged drives resume on their own (#139)**: When a drive is unplugged and plugged back in while dowse is running, dowse syncs it and watches it again within 15 seconds, without a restart. It also waits for drives when every registered folder is disconnected at startup. Thanks to `@xlat`!

### Fixed

- **Quitting the app keeps the sync's progress (#141)**: Quitting during a folder sync no longer waits for the file being read, and saves the files already done. The next start picks up the rest. This used to discard everything since the sync began. Thanks to `@xlat`!
- **Faster, lighter folder sync (#140)**: Comparing a folder with the index no longer reads the stored text of every file, and keeps a short fingerprint per file in memory instead of its full path. OCR keeps running while a drive is being compared. Thanks to `@xlat`!
- **Files without text are not retried on every sync (#140)**: Files Dowse could not get any text from were read again and counted as added each time. They are now tried again only when the file, the rules or the Dowse version changes. Thanks to `@xlat`!
- **Removable drives keep their index (#138)**: dowse now remembers which drive each folder was indexed from, using the volume serial number rather than the drive letter. When another drive takes the same letter, its files are neither indexed nor used to remove the documents of the original drive. Unplugging a drive while dowse is running or syncing no longer empties its index, and pictures waiting for OCR are no longer marked as failed. Folders indexed before this change are covered after their next sync, so connect each drive once under its current letter. A reformatted drive counts as a new one: remove its folder and add it again. Thanks to `@xlat`!
- **Quit really quits (#133)**: The app now closes within a few seconds. It used to stay in memory until the startup sync was done, which could take minutes when whole drives are indexed. An interrupted sync resumes at the next start. Thanks to `@xlat`!
- **Global shortcut on non-US keyboards (#134)**: The shortcut is now registered for the key that was pressed, whatever the keyboard layout, and shown with its real label. On a French keyboard, `Alt+²` now works; dowse used to register `Alt+ù` instead. Restart the app after changing keyboard layouts. Thanks to `@xlat`!
- **Clear message when a result cannot be opened (#135, #138)**: The app now says that the drive is not connected, that another drive uses its letter, or that the file was moved or deleted, in the app's language. This used to be shown in Chinese only. Thanks to `@xlat`!
- **OCR and `.gitignore` changes now reach existing files (#136)**: Turning OCR on for a folder that was already indexed could leave its images and scanned PDFs out of search for good, because startup only looked at files changed since the last run. Dowse now does one full sync of that folder the next time the app or `dowse watch` starts. If it is interrupted, it starts again next time. Thanks to `@xlat`!

## [1.5.4] - 2027-01-01

### Added

- **CLI in English and French (#128)**: Messages, errors, logs and `--help` are now available in English and French as well as Chinese. The CLI follows the Windows display language (English when it is neither Chinese nor French); override it with `--lang en|fr|zh` or the `DOWSE_LANG` environment variable. The desktop app and the text returned by MCP tools are unchanged. Thanks to `@xlat`!

### Changed

- **Finding files is much faster (#131)**: Folder syncs, `index` and `add` now list several folders at once and query each file only once, without administrator rights. dowse uses a quarter of the CPU's threads, up to 8, and at most 2 on a hard disk drive. Thanks to `@xlat`!

### Fixed

- **No more hang with an idle NTFS drive (#130)**: Quitting the app, rebuilding, or changing folders no longer waits for the next change on a drive that dowse follows through its NTFS change journal. Thanks to `@xlat`!
- **Syncs stay fast with many recognized pictures (#129)**: Adding an image or scanned PDF no longer goes through the whole list of pictures already sent to OCR. The time per image used to grow with the length of that list. Thanks to `@xlat`!
- **OCR no longer stalls when folders change (#129)**: Creating or deleting a folder whose name looks like a Windows short name (`ABC~1`) made dowse query the disk for every picture in the OCR list, which blocked OCR and live updates. With 240,000 pictures, each such folder took more than 30 seconds; any folder now takes about 0.04 seconds. Thanks to `@xlat`!
- **Dependency security update**: Updated `zbus` and `zbus_macros` to `5.19.3` for `RUSTSEC-2026-0752`.

## [1.5.3] - 2026-12-31

### Added

- **Accent-insensitive search (#124)**: Latin and Greek diacritics, ligatures (`œ`, `æ`) and letters such as `ł`, `ø`, `đ`, `ß` are now folded in filenames, body text, `path:` / `text:` filters, quoted phrases and highlighting, so `resume` finds `résumé`, `coeur` finds `cœur`, and vice versa. Decomposed (NFD) names copied from macOS match too, Cyrillic included; Cyrillic letters such as `й` stay distinct from `и`. When a query has accents, exact matches rank first. No rebuild is required: existing indexes keep working and new or changed files are covered automatically. To cover files that are already indexed, use **Rebuild all folders** in the app or run `dowse roots rebuild`. Thanks to `@xlat`!

- **`dowse roots rebuild` (#124)**: Rebuilds every registered folder in one pass, keeping per-folder options.

### Fixed

- **Rebuilding all folders no longer loses folders (#124)**: In the app and the CLI, all folders are now rebuilt into one new index that replaces the old one only when complete. Quitting midway keeps the full folder list, and folders on disconnected drives stay registered with their options.
- **Memory use while adding or syncing a folder (#127)**: Every added or changed file or folder kept about 1 MB or more in memory until the index was saved, so a drive with tens of thousands of files could use 20 GB or more. Adding 1,000 small files now peaks at about 50 MB instead of 1.1 GB. Thanks to `@xlat`!
- **No more endless updates when the index is on a watched drive (#127)**: Saving the index changed files that Dowse was watching, which made it save again, over and over. Dowse now ignores changes to its own index files (including Windows 8.3 short-path aliases).
- **Hardening, security & dependency updates**: Hardened cross-process storage locks, watcher resilience, PDF/Office parsing, OCR crash recovery, search ranking, MCP security, and desktop security (`e515b8a`); fixed Windows 8.3 short-path deduplication in `OcrQueue`; updated `zbus` to `5.19.2` for `RUSTSEC-2026-0724` along with npm/cargo minor and patch dependency updates (#122, #123); and satisfied Rust 1.101 clippy checks.

## [1.5.2] - 2026-12-24

### Added

- **Pre-index estimate modal & smart risk warnings**: Selecting a folder to index or add now opens a dry-run estimate dialog showing file counts, estimated index size, two-stage time breakdown, disk-space warnings, large chat-image queue alerts (naming the largest image subfolder), and nested-root conflict blocking before scanning starts.
- **Two-stage progress & novice discovery UX**: Added explicit Step 1 / Step 2 badges showing when docs and code become searchable immediately while OCR continues in the background, one-click cold-start folder picks, subtle syntax filter chips, a one-click "Reset to All types" recovery button on zero-result filtered searches, OCR match/queued indicators in image preview, and per-root `OCR` / `.gitignore` toggle pills in Settings.
- **Progressive disclosure, damped-spring motion & dynamic scroll-edge fades**: Added an analytical slightly-underdamped spring transition library (`transitions.ts`), CSS `@property`-driven vertical/horizontal/dual-axis scroll-edge fade masks (`scrollFade.ts`), staggered cold-start hero entrance, and compact warning-coupled disclosure layouts across `FolderInspectModal`, `SettingsPanel`, `ResultList`, `PreviewPane`, and `EmptyState`.

### Fixed

- **Whole-drive indexing resilience & tiled WinRT OCR**: Added tiled OCR recognition for tall scrolling screenshots and corrected EXIF orientation scaling; hardened writer lock recovery and shared OCR batch writes; stopped failed-OCR files from causing infinite startup reconcile loops; switched tokenizers to streaming extraction; added UTF-16 decoding and mixed-binary guards; skipped system trash/volume directories and zero-byte images; cached the index storage filter; accepted plain Windows paths in `preview` / `read_file_chunk`; and sped up startup reconciliation.
- **UI copy & visual polish**: Fixed the `fiWarnLargeOcr` directional wording (zh & en), removed duplicate local/offline phrasing in Settings → AI / MCP, refined `rpGroupLimits` (`Size & behavior` / `体积与行为`), fixed Svelte 5 middle-dot spacing on the storage path line, tinted tight free-space readouts amber when `low_disk_space` triggers, and eliminated awkward Chinese orphan line wraps.

## [1.5.1] - 2026-12-24

### Added

- **UI font size / zoom control (#120)**: Added independent WebView2 zoom (`80%`–`150%`, `10%` step) via `Ctrl+=` / `Ctrl+-` / `Ctrl+0` (including numpad equivalents) and a stepper + Reset control under **Settings → General**, persisted to `config.json` as `ui_scale` and restored on startup/page load without changing Windows display scaling. Hardened narrow zoomed viewports (`427×280` CSS px), and isolated zoom shortcuts from `ImageViewer` dialogs, shortcut cheat sheet, and hotkey capture mode. Thanks to `@peakzhaojngit` for the suggestion!
- **Global index overwrite guard**: `dowse index` now blocks unisolated writes from system temp directories and refuses single-root overwrites when the global index has `>= 2` registered roots unless `DOWSE_INDEX_DIR` or `--force` is explicitly provided.
- **Microsoft Store MSIX packaging & privacy pages (#110)**: Added MSIX build scripts, AppX manifest template, container adapters, and bilingual privacy policy pages on the site.
- **Three-layer pre-release verification suite**: Added the full-button UI E2E matrix (`npm run test:controls` / `test:e2e`), reusable isolated real-binary CLI/Guard/OCR/Watch/MCP smoke scripts wired into `ci.yml` and `release.yml` (with `verify-frontend` gating, Rust test/clippy/fmt gates, and installer size budget checks), and local `scripts/pre-release-check.ps1`.

### Fixed

- **Watch resilience, code-symbol queries & cached MCP `Searcher` (#119)**: Tolerated missing/offline registered roots during file watching, added resilient lowercase literal fallback for code-symbol and punctuation queries (e.g. `billing:ledger`, `{billing}:ledger`, IPv6 addresses, unbalanced tokens), isolated failing `multi_search` subqueries, accepted both CSV strings and JSON arrays for MCP `ext` / `exclude_ext`, and cached the MCP `Searcher` with live incremental/generation reload.
- **Zoom toast ghosting & Settings overlap**: Replaced the semi-transparent `.toast` backdrop and light-theme inner highlight shadow with dedicated opaque `--toast-bg` / `--toast-shadow` tokens, cleared lingering toasts when opening Settings, and silenced toast creation when zooming inside Settings.
- **Index & Rules numeric input save crash**: Fixed a `TypeError` on `maxTextFileMbText.trim()` when saving or clearing the "Max plain-text size (MB)" field in `SettingsPanel.svelte` under Svelte 5 numeric input binding.

### Changed

- **Dependency updates**: Upgraded `notify` to `9.0.0` (#118), `windows` to `0.101.0`, `tokio`, and frontend development dependencies; ignored Tauri `2.13+` in Cargo Dependabot until paired upgrades land.

## [1.5.0] - 2026-12-17

### Added

- **Workspace anti-pollution rules & 32 KB head-only text cap**: Added `.gitignore` and `.dowseignore` rule evaluation (`.dowseignore` always honored), `exclude_exts`, global `ignore_patterns`, separate `max_text_file_mb` cap, and `head_only_text_kb` (default `32 KB` prefix indexing for oversized text/data files) across full builds, incremental reconciliation, and live watching.
- **Built-in & shareable JSON rule presets**: Added `dowse rules preset list|show|apply` (`code-workspace`, `docs-archive`, `hybrid`, `minimal-clean`) and `dowse rules export` / `dowse rules import` single-file JSON preset workflows.
- **Dry-run preflight & per-root policy overrides**: Added `dowse inspect <DIR>` (`--gitignore`, `--ocr`, `--top`, `--json`) for zero-content pre-index sizing and top-contributor reporting, plus per-root `.gitignore` and offline OCR switches via `dowse add --gitignore --ocr` and `dowse roots list|set`.
- **MCP exclusion filters & hit anchors**: Added `exclude_ext` and `exclude_path` filters plus 1-based `first_line` and `first_page` content hit anchors to `search` and `multi_search`.
- **Configurable line-jump editor**: Added a **Line-jump editor** selector in Settings → General (`auto`, `VS Code`, `Antigravity IDE`, `Cursor`, `Windsurf`, `Trae`, `Zed`, `Sublime Text`, `Notepad++`, JetBrains IDEs, custom executable picker, or system default) with live preview pill synchronization and family-aware line-jump CLI arguments.
- **Unified custom floating tooltips & refreshed twin-circle brand icons**: Unified hover tooltips across Pin (`Ctrl+D`), Maximize (`F11`), Settings (`Ctrl+,`), preview toolbar badges/steppers, and result pagination, and updated the app, tray, site, and MCPB icons.

### Changed

- **Multi-root desktop & tray UI polish**: Updated the idle view to show compact root quick-filter pills with an expandable `+N` drawer, bounded and added a filter box to the Settings folder list for large multi-root workspaces, added repo context badges on result rows, and capped the tray folder submenu at 10 entries with disambiguated basenames.
- **Atomic search history & structured diagnostics**: Moved `search_history` persistence from WebView2 `localStorage` into atomic `config.json` writes so cleared/updated queries survive abrupt termination, introduced unified `dowse::diag` millisecond-precision local timestamps with single-line structured output across core and desktop logs, and isolated spawned child `stdio` from `dowse.log`.

## [1.4.0] - 2026-12-14

### Added

- **Scanned image-only PDF offline OCR**: Textless scanned PDFs (up to 25 pages per
  file) automatically render through built-in `Windows.Data.Pdf` into the background
  `Windows.Media.Ocr` queue with `0 B` of bundled model bloat, preserving 1-based
  `\x0C` page numbers alongside embedded-text PDFs (#99).
- **Broader developer & notebook format coverage**: Expanded built-in text/code
  extraction from 37 to 78+ extensions (`.svelte`, `.astro`, `.kt`, `.swift`,
  `.dart`, `.zig`, `.proto`, `.graphql`, `.tf`, `.wgsl`, etc.), added well-known
  extensionless developer files (`Dockerfile`, `Makefile`, `Justfile`, etc.), safe
  `.env.example` templates, and clean Jupyter `.ipynb` `cells[].source` extraction
  that skips `outputs` base64 images (#99).
- **Filename pinyin search & highlighting**: Added filename-only full-pinyin,
  initial-letter, and common heteronym prefix indexing (`name_autocomplete_prefix`,
  backward-compatible with schema `v6` and zero body-index bloat) plus CJK filename
  match highlighting (#99).
- **In-file multi-match stepper, page/line badges, code coloring & direct editor
  line-jump**: Added `Searcher::preview_windows`, `[ ‹ 1 / N › ]` (`Alt+↑` / `Alt+↓`)
  in-file match navigation, 1-based PDF page and code line badges, zero-dependency
  lexical code syntax highlighting preserving `<mark>`, and zero-console-flash
  `Cursor` / `VS Code` `--goto file:line` opening via `Ctrl+Shift+Enter` or the
  interactive line pill (#99).
- **Dual desktop themes & hardware micro-craft**: Added `Framed Sheet` (light),
  `Smoked Mica` (dark), and `System` (`auto`) themes with flicker-free opaque
  rendering, GPU spring selection gliders, and 3x Retina media (#98).
- **Multi-root Settings manager, cold-start quick-pick & window persistence**:
  Added full multi-folder management (per-root document counts, add, remove,
  per-root rebuild, and sequential `rebuild_all_roots`), cold-start 1-click
  `Desktop / Documents / Downloads` chips with bare drive-root confirmation guard,
  and persistent user-dragged `window_position` (with multi-monitor clamping and
  unplugged-monitor fallback) plus `pinned` resident-window state (#99).
- **AI Agent MCP expansion (`multi_search`, `recent_files`, anchor `preview`,
  prompts & 1-click client setup)**: Added `multi_search` (parallel synonym fan-out
  fused via Reciprocal Rank Fusion, `k = 60`), `recent_files` (zero-keyword fast-field
  `mtime` timeline with relative/ISO `since` and inline OCR excerpts), sibling-safe
  `path_prefix` directory scoping, multi-window `preview` returning `page`, `line`,
  and Unicode `char_offset` anchors for direct `read_file_chunk` jumping, 3 built-in
  MCP prompts (`inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`),
  and a dedicated `AI / MCP` Settings tab with 1-click setup for Claude Code, Cursor,
  Claude Desktop, and Codex CLI (#99).
- **Hardened Secret Firewall**: Added non-overridable credential path isolation
  (`dowse::is_sensitive_path`) blocking `.env*` (while allowing `.env.example`
  templates), `.ssh`, `.gnupg`, `.aws`, `.azure`, `.kube`, `.npmrc`,
  `terraform.tfstate*`, and private keys (`*.pem`, `*.key`, `id_rsa`, etc.) across
  indexing, startup reconciliation (purging legacy entries), and MCP reads (#99).

### Changed

- Enforced `32 MiB` per-entry and `96 MiB` per-archive decompressed XML ceilings
  across `.docx`, `.xlsx`, and `.pptx` extraction to guard against high-ratio zip
  bombs (#99).
- Upgraded `tantivy` (`0.27`), `tantivy-jieba` (`0.21`), `pinyin` (`0.11`), `clap`,
  and frontend `motion` (`14.14`), and added automated CI verification of Tauri
  Rust/npm package minor-version alignment (#106).
- Redesigned the bilingual product website (`https://lter.space/dowse/`) and
  refreshed all 6 multilingual READMEs (#94–#99).

## [1.3.0] - 2026-12-09

### Added

- Staged live indexing progress (`Scanning → Indexing → Committing → Merging`)
  with accurate total progress bars once enumeration completes, mirrored in the
  system tray tooltip (#71).
- Custom index storage location in Settings → General showing disk usage and
  free space, with safe copy → verify → atomic switch → cleanup migration of
  index, rules, and OCR cache shared automatically across Desktop, CLI, and MCP
  (#71).
- Default skipping of dehydrated cloud-only placeholder files (OneDrive, iCloud,
  Synology Drive) during indexing, configurable in Settings → Index rules and
  via `dowse rules set --skip-cloud true|false` (#81).
- Window maximize / restore toggle (`F11`, top-right button, or double-clicking
  blank title-bar space), persistent custom window sizing across restarts, and
  monitor work-area clamping (#64).
- Comma-separated multi-tag AND queries (ASCII and fullwidth commas) and
  `text:` / `content:` body-only operators excluding filename-only hits (#61).
- Crash-safe generational full index rebuilds that build and validate into an
  isolated `generations/` directory before atomically flipping the active
  pointer (#52).

### Changed

- Upgraded Rust (`zip` 9.9, `rmcp` 3.11, `serde_json` 1.0.157, etc.) and
  frontend (`@sveltejs/kit` 3, `vite` 8, `typescript` 6) dependencies to clear
  Cargo and npm security advisories; raised workspace MSRV to Rust 1.89+.
- Refreshed all README translations, OpenCode-based screenshots, and animated
  demo GIFs (`docs/screenshots/demo.gif` and `docs/screenshots/demo.zh-CN.gif`).

### Fixed

- Preserved existing indexed roots when adding a folder fails, and silenced
  caught panic output from third-party PDF/document extractors (#80).
- Loaded OCR images via in-memory streams so hidden images are recognized,
  isolated failed OCR results from the cache, and auto-invalidated legacy v1.2.1
  empty OCR cache entries on startup (#72).
- Prevented indexing UI freezes and potential OCR worker shutdown deadlocks.

## [1.2.1] - 2026-10-09

### Fixed

- Keep native and framework window visibility synchronized so the overlay can be
  summoned again after losing focus; defer hiding outside the activation callback
  and ignore stale hide requests.
- Escape hides the main window after returning from the image viewer, while
  dialogs and settings continue to consume Escape first.
- Remove the whole-panel fade and scale animation on summon to prevent flashing.

### Changed

- Always use an opaque window. Remove Acrylic/Mica effects, transparency settings,
  tray controls and obsolete configuration fields; preserve other saved preferences.
- Add browser regression checks for image viewing, Escape handling and stable
  panel opacity, plus a native Windows reopen smoke-test script.


## [1.2.0] - 2026-10-09

Withdrawn due to window reactivation and Escape regressions; superseded by 1.2.1.

### Added

- Expand image previews into a window-filling viewer with fit-window, fit-width,
  actual-size, zoom and drag-to-pan controls. Escape returns to the original preview.

### Changed

- Image previews use the available pane space instead of a fixed 260-pixel height;
  OCR text can be expanded separately.
- Updated frontend dependencies and patched source-map-js and cookie advisories.

### Fixed

- Keep the Windows overlay visible during native window dragging and resizing.
- Migrate legacy `dowse-app` installations while preserving configuration and index
  data; repeated launches now activate the existing desktop instance.
- Use rmcp's concrete initialization response type instead of the legacy
  `ServerInfo` alias.

## [1.1.0] - 2026-09-17

### Added

- The read-only MCP server can page through indexed content with `read_file_chunk`.

- Paginated overlay search results with a compact page control, total-result
  count, and keyboard navigation across page boundaries.
- Japanese, Korean, Spanish, and Italian README translations.
- A language-aware Help & Feedback tray menu with links to the user guide and
  GitHub's bug/feature request chooser.

### Changed

- MCP tools publish output schemas, report the package version, and cap search
  result pages at 100 hits.

- Refreshed the README screenshots at higher resolution with transparent
  corners and added a deterministic screenshot-capture script.
- New installations now start with the window transparency effect disabled;
  existing saved preferences remain unchanged.
- Rebalanced the overlay header typography and search icon so its search,
  filter, and utility controls share a more cohesive visual scale.
- Reworked the GitHub Pages site around the current desktop workflow, with
  updated screenshots, settings and pagination details, and practical Chinese
  and English user guides.

### Fixed

- Live file and directory events apply the same excluded-directory rules as full indexing.

- Settings can now be opened with `Ctrl+,` from anywhere in the overlay, from
  the new top-right settings button, or from the tray menu.

## [1.0.0] - 2026-08-10

### Added

- The frameless overlay can now be moved by dragging blank space in the search
  header, and resized from any edge or corner down to a readable minimum size.
- The results/preview divider can be dragged to resize both panes. The chosen
  ratio is remembered, clamped to readable minimum widths, and can also be
  adjusted from the keyboard.

### Fixed

- Separate typeahead recall from relevance analysis. CJK runs use a dedicated
  Unicode character-position index, while Latin/numeric words use index-time
  edge prefixes; jieba is now only a ranking boost and cannot add results when
  its token boundaries change (`北极星计`, `周会纪`, etc.).
- Prevent a late indexing-progress event from leaving the full-screen indexing
  view on top of valid search results after a rebuild finishes. The backend now
  emits an authoritative settled snapshot on the same event channel, and the
  frontend reduces progress and snapshots through one tested state transition.

### Changed

- Upgraded the desktop frontend to Vite 8.2 and Motion 13, and the MCP server
  stack to rmcp 3.1.1.
- The index schema is now version 6; existing indexes must be rebuilt once to
  populate the CJK-position and word-prefix autocomplete fields.
- CI now verifies frontend state tests, Svelte diagnostics, production builds,
  and high-severity npm advisories. The release workflow can also build a
  seven-day Windows candidate artifact for pre-release installation testing.

## [0.10.0] - 2026-07-21

### Added

- Inline query operators, shared by CLI, overlay, and MCP alike: `path:关键词`
  (match on the file path), `mtime:>2026-01-01` / `mtime:<=2026-07` (modified
  date, `> >= < <=`, dates as `YYYY-MM-DD` or `YYYY-MM`), `size:>10mb` /
  `size:<500kb` (units kb/mb/gb, 1024-based), uppercase `OR` for grouping
  (space-separated terms inside a group stay AND), and `-term` / `NOT term`
  to exclude. Queries without operators behave exactly as before, and
  malformed operands (e.g. `mtime:>abc`) return a clear error instead of
  silently degrading into an ordinary search term.
- The overlay's `Ctrl+,` panel grew into a full settings panel with two
  tabs. General: rebind the summon hotkey visually (capture a combination,
  instant re-registration with rollback if the new key is taken),
  transparency effect and tier, autostart, and interface language
  (follow system / 中文 / English, applied on restart) — all previously
  tray-only or config-file-only. Index rules keep their existing tab.
- The overlay's "Add folder" now uses the same incremental path as
  `dowse add`: only the new folder is scanned (NTFS MFT fast enumeration
  included), other roots' documents stay untouched, and the completion
  report includes the oversize-skip count.

### Changed

- The index schema is now version 5 (a tokenized path field backs the new
  `path:` operator). Existing indexes must be rebuilt once after upgrading;
  opening an older index reports a clear error asking for a rebuild.

## [0.9.0] - 2026-07-19

### Added

- Index rules are now configurable instead of hardcoded, persisted as a
  `-rules.json` file next to the index: excluded directory names, extra
  plain-text extensions, and the per-file size cap (default unchanged: skip
  node_modules/target/.git/.venv/__pycache__, 20MB cap). All three indexing
  paths honor them — full rebuild, live file-watch, and startup
  reconciliation — and the NTFS MFT fast path now applies directory
  exclusions, which it previously skipped. New `dowse rules show` and
  `dowse rules set --exclude a,b --add-ext rst,adoc --max-file-mb 50`
  commands; `dowse status` prints the active rules, and rebuild reports call
  out how many files were skipped for exceeding the size cap.
- The MCP `search` tool is now on par with the CLI: `sort`
  (relevance / mtime / size), comma-separated multi-extension `ext`, and
  `offset` pagination with a `total_hits` count in the response.
  Non-relevance sorts omit the meaningless BM25 score, matching CLI
  behavior. `index_status` also reports the active index rules.
- The overlay remembers recent searches: a query is recorded when a result
  is actually opened (not on every keystroke), the last 10 are kept locally,
  and an empty input shows them — ↑↓/Enter to reuse, Delete to remove one,
  plus a clear-all action. Fully keyboard-driven and bilingual.
- `dowse add <dir>` incrementally indexes an additional root into the
  existing index — only the new directory is scanned and upserted, documents
  from other roots stay untouched (unlike `dowse index`, which rebuilds from
  scratch). The incremental path uses the same NTFS MFT fast enumeration and
  honors the same index rules as a full rebuild, and re-scanning an
  already-registered root is idempotent.
- The overlay gained an index-rules panel (`Ctrl+,`): view and edit excluded
  directories, extra text extensions, and the per-file size cap without
  touching the CLI, with a rebuild reminder and a one-click rebuild for
  single-root setups. Rebuild completion reports now call out how many files
  were skipped for exceeding the size cap.
- The overlay now measures its two core latency targets — hotkey-to-visible
  and keystroke-to-results-rendered — and writes them to the rotating log
  (`perf` lines), so the README's design targets are finally measurable on
  real usage rather than "not measured".

## [0.8.3] - 2026-07-14

### Added

- The Windows installer now bundles the `dowse` CLI as a Tauri sidecar and
  adds the install directory to the user PATH, so `dowse` — and
  `claude mcp add dowse -- dowse mcp` — work out of the box for GUI installs.
  The uninstaller removes the PATH entry. (#13)
- MCP tools now carry `title` and `readOnlyHint` annotations, as required by
  the Claude connectors directory and used by MCP clients for auto-permission
  decisions.
- A privacy policy (PRIVACY.md), an MCPB desktop-extension package for Claude
  Desktop (`mcpb/`), and a landing page at <https://lter.space/dowse/>.

### Changed

- dowse now has a Chinese name: 问渠 ("ask the channel", from Zhu Xi's poem
  that also explains the index: clear water comes from a living source).
- The MSI bundle is paused for this release: with the bundled CLI it exceeds
  the 15MB installer budget (16.96MB) and WiX does not run the NSIS PATH
  hooks, which would leave MSI installs with an inconsistent `dowse` command
  experience. NSIS setup.exe (14.31MB, within budget) is the sole installer
  until proper WiX Environment support lands.

## [0.8.2] - 2026-07-13

### Changed

- Crate README now carries the MCP Registry ownership marker (mcp-name)
  required for listing on the official registry.

## [0.8.1] - 2026-07-13

### Fixed

- Fixed a docs.rs build failure: the crate pinned a Windows documentation
  target, which docs.rs's Linux build machine cannot cross-compile a C
  dependency for. Documentation now builds with the default Linux target;
  the Windows-only API surface is visible in a local build instead.

## [0.8.0] - 2026-07-13

### Added

- `dowse status` reports the index location, document count, on-disk size,
  root directory, and last-updated time. `dowse search` gained `--ext`
  (comma-separated extension filter) and `--sort` (relevance / mtime / size);
  non-relevance sort orders hide the otherwise meaningless BM25 score, and an
  empty query now returns a clear error instead of an empty result set.

### Changed

- The `dowse-core` and `dowse-cli` crates are merged into a single `dowse`
  package that is both the search library and the command-line tool. The CLI is
  installable with `cargo install dowse`; consumers that want only the search
  engine can depend on the crate with `default-features = false` to leave out
  the CLI and its dependencies.
- Rustdoc coverage was completed across the crate: the crate root and public
  items are documented, several with runnable examples, and `missing_docs` is
  now enforced as a lint.
- CI gained a dependency security audit and a non-Windows compile check.

### Fixed

- Malformed-file panic protection, previously scoped to PDF extraction only,
  now wraps every format the extractor handles. A panic while extracting any
  one file is caught and downgraded to "no text" for that file, rather than
  risking a poisoned shared index-updater lock that could stall the watch and
  OCR pipelines.

## [0.7.0] - 2026-07-08

### Added

- Interface text follows the system language in Chinese or English. The overlay
  dropdowns, search placeholder, result count, empty-state guidance, preview
  hints, pin tooltip, shortcut bar, and shortcut overlay, together with the tray
  tooltip, the tray and right-click menus, and the folder-selection dialog, are
  drawn from a dictionary. A Chinese system UI shows Chinese, everything else
  shows English. The choice is made once at startup; there is no runtime switch.

### Changed

- Text is now tokenized by script: CJK runs go to jieba, Latin/digit runs split
  on alphanumeric boundaries, and every token is lowercased. Searches are now
  case-insensitive (`api` matches `API`), and hyphenated or mixed terms are
  found by their parts (`covid`, `19`, and `covid-19` all match `covid-19`).
  Token positions are sequential, which makes quoted phrase queries more
  accurate. Chinese segmentation is unchanged.
- The index schema is now version 4. Existing indexes must be rebuilt once
  after upgrading; opening an older index reports a clear error asking for a
  rebuild.

### Fixed

- Fixed a bug where incremental indexing could stop permanently after the index
  writer collided with a real-time anti-virus scan. Reopening the writer hit a
  lock-ordering deadlock and never recovered, so files renamed or created after
  the collision were not indexed until the next full rebuild. Reopening now
  reuses the existing write lock and recovers cleanly.

## [0.6.1] - 2026-06-25

### Added

- Indexing progress is now shown live. During the text phase a running counter
  and the current file name are displayed (long paths elided in the middle, no
  progress bar or percentage). During the OCR backfill pass a single progress bar
  reports images recognized out of the known total, without covering search
  results. Hiding and re-summoning the window resumes from a fresh snapshot
  rather than a blank or stale state, and the tray tooltip mirrors the same
  status.
- The tray menu shows the active index folder and its document count, plus a
  "Change index folder…" action that triggers a full rebuild; the overlay empty
  state shows the current index root and offers a change-folder entry.
- Process stdout and stderr are redirected to a size-rotating log file under
  `%LOCALAPPDATA%\dowse\logs`, backed by a panic hook that records the crashing
  thread, location, and message. Release GUI builds previously had no console and
  lost all diagnostics silently.

### Changed

- OCR results are written back to the index in batches (32 images or a 5-second
  window, whichever comes first) instead of one commit per image. The
  anti-virus-contention retry-and-backoff that previously guarded only full
  rebuilds now also covers incremental updates and OCR write-back.
- Remote Desktop sessions are no longer unconditionally downgraded to a
  solid-color material. Recent Windows RDP pipelines usually render Acrylic and
  Mica correctly; when they do not, the tray transparency toggle remains
  available as a fallback.

### Fixed

- Fixed an I/O storm during large image-corpus indexing, where committing after
  every recognized image was the root cause of intermittent crashes,
  multi-second window-summon lag, a frozen background-OCR counter, and searches
  returning nothing while indexing was in progress. Under a stress retest of
  roughly 5,100 images plus over ten thousand text documents, indexing completed
  with zero crashes, every image recognized, and search available throughout.

## [0.6.0] - 2026-06-22

### Added

- NTFS fast path. On NTFS volumes with administrator rights, the initial index is
  built by enumerating the Master File Table, real-time monitoring is driven by
  the USN Journal instead of file-system-event watching, and startup
  reconciliation replays from a persisted journal cursor. Without a volume handle
  (non-administrator or non-NTFS) the tool falls back silently to the directory
  walk plus file-watch path; both paths produce identical results, and one
  machine can serve one drive over the fast path and another over the slow path.
- A `Ctrl+/` overlay lists the keyboard shortcuts.
- The footer reports the elapsed time of the current search, and the result count
  animates when it changes.

### Changed

- Indexing streams its progress instead of blocking with no feedback until it
  finishes.

### Fixed

- Fixed a durability bug where a reversed OCR-queue persistence order could
  permanently lose recognized image text.
- Hardened index-directory deletion on Windows with a handle-release
  retry-and-backoff; the missing backoff was also the root cause of several
  intermittent integration-test failures.
- Fixed a crash when a full rebuild collided with real-time anti-virus scanning,
  using whole-run retry plus dynamic concurrency reduction.
- Several robustness fixes: the OCR queue no longer accumulates stale historical
  entries or builds duplicate queues for the same directory; a failed fast-path
  startup now rejoins the slow path for the current run instead of silently
  stalling; and large-directory walks were moved off the file-watch callback
  thread.

## [0.5.0] - 2026-06-08

### Added

- OCR pipeline. Text inside screenshots and images is recognized and indexed,
  using the Windows-native OCR engine (Windows.Media.Ocr), fully offline, on a
  low-priority queue served by a worker pool. Scope is PNG/JPG/JPEG/WebP/BMP up
  to 20MB. The queue is persisted, so restarting mid-pass does not re-recognize
  already-processed images. Each image is indexed in two forms — the raw OCR
  output and a CJK-space-collapsed variant — to hedge against segmentation gaps.
  Without an OCR language pack installed, the pipeline disables itself and logs a
  single line instead of crashing. The preview pane now renders the source image
  alongside the matched OCR text.
- Type and sort controls in the overlay: a type filter (All / Documents / Code /
  Images, `Ctrl+P`) and a sort order (relevance / newest / oldest / largest,
  `Ctrl+S`), presented as two ghost-style dropdowns that stay near-invisible
  until a non-default value is chosen; changing either re-runs the search.
- A native Windows context menu on result rows: open, open containing folder,
  copy full path, and copy file name.
- A pin toggle on the input bar that keeps the overlay open when it loses focus.
  The state is session-only and not persisted; Esc and the global hotkey still
  hide the window.

### Changed

- The index schema was upgraded to v3: mtime and size gained FAST attributes
  (a prerequisite for sorting), and a new `kind` field distinguishes text
  documents from OCR'd images. **The index must be rebuilt after upgrading.** An
  old index is detected and you are guided to rebuild it rather than kept
  silently compatible.

## [0.4.2] - 2026-05-27

### Added

- MCP server. `dowse mcp` starts a read-only server over stdio that exposes three
  tools — search, preview, and index_status — to AI agents.

### Fixed

- Fixed a duplicate window frame, a non-responsive transparency knob, and a
  path-prefix leak in result paths.

## [0.4.1] - 2026-05-24

### Added

- Office document extraction: DOCX, XLSX, and PPTX contents are indexed and
  searchable.

### Changed

- The transparency control was consolidated into a single entry point with a
  three-step knob.

### Performance

- Phrase-query latency dropped by an order of magnitude by bounding the
  snippet-generation scan window.

## [0.4.0] - 2026-05-20

### Changed

- The interface was rebuilt around the Raycast layout language — an input bar,
  result list, preview pane, and bottom action bar — with reworked spacing,
  corner radii, and type scale. Result rows gained a right-aligned type hint and
  a solid-block selection state. Three fixes came from real-use feedback: the
  window grew from 720×480 to 750×500; the dark-glass material was made genuinely
  translucent instead of a muddy gray; and the row-title weight and placeholder
  opacity were reduced. dowse keeps its own icon, aqua accent, and Inter + MiSans
  font stack; none of Raycast's logo, icons, or brand color are used.

## [0.3.0] - 2026-05-17

### Added

- Incremental indexing. File-system events drive incremental updates while the
  app is running, and an mtime/size comparison reconciles changes made while it
  was not. The same mechanism backs both the resident app and a `dowse watch`
  command.
- Visual polish: a monospace font, aqua highlighting, a floating scrollbar, a
  summon cursor animation, and system-associated file-type icons in result rows
  and the preview pane.
- A finalized application icon and a tray silhouette that switches between light
  and dark with the taskbar theme.
- Public-release scaffolding: a bilingual README, dual MIT / Apache-2.0
  licensing, contribution and security guides, and continuous integration.

### Changed

- Empty-state copy was rewritten as terse declarative text.

## [0.2.1] - 2026-05-02

### Changed

- Overlay transparency and corner radius were tuned toward the system-native
  Acrylic material, and the Inter + MiSans font stack was adopted.
- Result-list and preview fonts were adjusted so line height and size align with
  system conventions in mixed Chinese and English text.

## [0.2.0] - 2026-04-30

### Added

- CLI indexing and search: Chinese word segmentation (jieba), automatic GBK
  encoding detection, BM25 ranking, and search-result highlighting. Multi-term
  queries default to AND semantics.
- Overlay prototype: a global hotkey (Alt+`), an Acrylic-material window, and
  full keyboard navigation (↑↓ / Enter / Ctrl+Enter / Ctrl+C / Esc).

### Fixed

- Fixed a slice panic caused by overlapping jieba segments in highlight ranges.
- The index root directory is no longer skipped by exclusion rules.

[Unreleased]: https://github.com/ltspace/dowse/compare/v1.6.0...HEAD
[1.6.0]: https://github.com/ltspace/dowse/compare/v1.5.4...v1.6.0
[1.5.4]: https://github.com/ltspace/dowse/compare/v1.5.3...v1.5.4
[1.5.3]: https://github.com/ltspace/dowse/compare/v1.5.2...v1.5.3
[1.5.2]: https://github.com/ltspace/dowse/compare/v1.5.1...v1.5.2
[1.5.1]: https://github.com/ltspace/dowse/compare/v1.5.0...v1.5.1
[1.5.0]: https://github.com/ltspace/dowse/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/ltspace/dowse/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/ltspace/dowse/compare/v1.2.1...v1.3.0
[1.2.1]: https://github.com/ltspace/dowse/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/ltspace/dowse/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/ltspace/dowse/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/ltspace/dowse/compare/v0.10.0...v1.0.0
[0.10.0]: https://github.com/ltspace/dowse/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/ltspace/dowse/compare/v0.8.3...v0.9.0
[0.8.3]: https://github.com/ltspace/dowse/compare/v0.8.2...v0.8.3
[0.8.2]: https://github.com/ltspace/dowse/compare/v0.8.1...v0.8.2
[0.8.1]: https://github.com/ltspace/dowse/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/ltspace/dowse/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/ltspace/dowse/compare/v0.6.1...v0.7.0
[0.6.1]: https://github.com/ltspace/dowse/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/ltspace/dowse/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/ltspace/dowse/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/ltspace/dowse/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/ltspace/dowse/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/ltspace/dowse/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/ltspace/dowse/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/ltspace/dowse/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/ltspace/dowse/releases/tag/v0.2.0
