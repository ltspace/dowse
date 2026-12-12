[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | 한국어 | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse 로고">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Windows용 로컬 전문 검색 &amp; 스크린샷 OCR — 15 MB, 100% 오프라인, 단축키 하나로 즉시 호출.</strong><br>
  파일 이름, PDF 및 Office 문서, 소스 코드, 스크린샷 속 텍스트를 밀리초 단위로 검색하고 읽기 전용 MCP 서버로 AI 에이전트와 연동하세요.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>v1.3.0 다운로드</strong></a> ·
  <a href="https://lter.space/dowse/en/">웹사이트</a> ·
  <a href="https://lter.space/dowse/en/guide/">사용자 가이드</a> ·
  <a href="#mcp-서버">MCP 설정</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="최신 릴리스"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="총 다운로드"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub stars"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI 상태"></a>
  <a href="#라이선스"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="라이선스"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="플랫폼: Windows">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.89%2B%20(2024)-orange?logo=rust&logoColor=white" alt="Rust 1.89+ (2024 edition)"></a>
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP 서버 점수"></a>
</p>

<p align="center">
  <a href="#다른-도구와의-비교">도구 비교</a> ·
  <a href="#주요-기능">주요 기능</a> ·
  <a href="#빠른-시작">빠른 시작</a> ·
  <a href="#검색-문법">검색 문법</a> ·
  <a href="#오버레이-단축키">단축키</a> ·
  <a href="#mcp-서버">MCP 연동</a> ·
  <a href="#지원-형식-및-제한-사항">지원 형식</a> ·
  <a href="#성능-지표">성능</a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="opencode 코드베이스를 검색하는 Dowse 라이브 데모: 입력 즉시 검색, TypeScript 코드 미리보기, 이미지 OCR 및 확대 뷰어, 설정 화면">
</p>

---

## 다른 도구와의 비교

| 기능 | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows Search | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| 오픈 소스 & 텔레메트리 제로 | ✓ (`MIT / Apache-2.0`) | ✗ (비공개 소스 프리웨어) | ✗ (비공개 소스, GUI에 애널리틱스 명시) | ✗ (OS 내장 기능) | ✓ (`EPL / GPL`) |
| 파일명 및 즉시 검색 | ✓ | ✓ (가장 빠른 MFT 파일명 인덱스) | ✓ | ✓ | ✓ |
| 영구 문서 전문 인덱스 | ✓ (디스크 기반 Tantivy BM25) | 1.4: 요청 시 스캔 · 1.5α: 선택적 인메모리 (~1 GB 범위 권장) | ✓ (폭넓은 형식 지원) | 인덱싱 폴더 및 IFilter에 의존 | ✓ (Java / C+SQLite 또는 ES) |
| 오프라인 스크린샷 / 이미지 OCR | ✓ (내장 `Windows.Media.Ocr`, 추가 팩 불필요) | ✗ (네이티브 OCR 없음) | 별도 OCR 빌드 | OS / 버전에 따라 다름 | DocFetcher: ✗ · sist2: 선택적 Tesseract |
| 중국어 단어 분리 & GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (리터럴 / 부분 문자열) | ✓ | 제한적 | DocFetcher: 제한적 · sist2: trigram |
| 전역 단축키 오버레이 | ✓ (`Alt+\`` + 확대 / OCR 뷰어) | ✓ | ✗ (일반 창) | ✓ (`Win` 키) | ✗ (Java 창 / 웹 UI) |
| 내장 AI MCP 서버 + CLI | ✓ (`dowse mcp` + `PATH` 등록 CLI) | CLI (`es`), 내장 MCP 없음 | ✗ | ✗ | sist2: CLI/웹 지원, MCP 없음 |
| 클라우드 자리 표시자 보호 | ✓ (OneDrive/iCloud 자리 표시자 기본 건너뛰기) | 메타데이터만 조회해 안전 | 설정에 따라 다름 | OS 관리 | ✗ (클라우드 파일 자동 다운로드 유발 가능) |
| Windows 설치 크기 / 환경 | ✓ (Rust + Tauri 2, `14.66 MiB`) | ✓ (초경량 C/C++) | OCR 팩 포함 시 용량 큼 | OS 내장 | Java VM / Linux 중심 (웹 UI 또는 Docker) |

**다른 도구와의 역할 분담:**

- **런처(`Listary`, `Flow Launcher`, `Raycast for Windows`)를 보완**: 런처는 앱 실행, 클립보드 기록, 플러그인 연동에 강점이 있지만, 영구적인 디스크 전문 + 이미지 OCR 인덱스를 유지하는 대신 파일명이나 Windows Search, 수동 영역 OCR에 의존합니다.
- **로컬 RAG / MCP 전용 스택(`ripgrep-all`, Python/벡터 MCP)보다 가볍고 결정적**: `rga`는 영구 인덱스 없이 매번 PDF를 스캔하고, 벡터/RAG 스택은 GB 단위 모델과 Python/Ollama 런타임을 요구합니다. `dowse`는 사람(`Alt+\``)과 AI 에이전트(`dowse mcp`)가 함께 쓰는 단일 `14.66 MiB` 네이티브 인덱스를 제공합니다.

---

## 주요 기능

| | |
|---|---|
| 🔍 **즉시 파일명 및 타이핑 검색** | 접두사 및 CJK 문자 재현율과 BM25 관련도 순위로 입력과 동시에 결과 제공 |
| 📄 **문서 및 소스 코드 전문 검색** | 일반 텍스트, Markdown, 37개 내장 텍스트/코드 형식(사용자 정의 확장자 추가 가능), PDF, DOCX, XLSX, PPTX 지원 |
| 🖼️ **오프라인 스크린샷 OCR & 확대 뷰어** | `Windows.Media.Ocr`로 PNG / JPG / WebP / BMP 텍스트를 로컬에서 추출하며, 1%–800% 줌/팬 뷰어와 일치어 강조 OCR 서랍을 제공 |
| 🈶 **중국어 단어 분리 & GBK 지원** | trigram 대신 `jieba` 형태소 분리 + BM25 순위화를 적용하고 `chardetng`로 레거시 GBK 인코딩을 자동 감지 |
| ⚡ **증분 및 클라우드 안전 인덱싱** | 실시간 파일 감시와 시작 시 `mtime`/크기 대조, 관리자 권한 NTFS MFT / USN Journal 고속 경로, OneDrive / iCloud / Synology Drive 클라우드 자리 표시자 기본 제외 |
| 🛡️ **크래시 안전 재구축 & 저장 위치 이전** | 전체 재구축 시 독립된 세대 디렉터리에서 빌드 및 검증 후 원자적으로 전환하며, 설정에서 안전하게 저장 위치 이전(`복사 → 검증 → 전환`) 및 데스크톱·CLI·MCP 간 자동 동기화 지원 |
| 🤖 **읽기 전용 MCP 서버** | 쓰기 경합 없이 `stdio`를 통해 `search`, `preview`, `read_file_chunk`, `index_status`를 AI 에이전트에 제공 |
| 🔒 **로컬 우선 & 텔레메트리 제로** | 인덱스는 내 디스크에만 저장되며, 네트워크 전송과 텔레메트리 없이 릴리스별 SHA-256 체크섬 검증 지원 |

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="스크린샷 OCR과 PDF 본문에서 오류 코드 ERR_TAX_403을 즉시 검색하는 Dowse 데모">
  <br><sub><b>일상 스크린샷 OCR + PDF 검색 데모</b> — 채팅 오류 스크린샷 속 텍스트를 오프라인 OCR로 찾아내고 관련 PDF 문서까지 바로 이동</sub>
</p>

<p align="center">
  <img src="docs/screenshots/hero.png" alt="실시간 검색 결과와 구문 강조 미리보기를 표시하는 Dowse 데스크톱 오버레이">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="이미지 확대 버튼과 일치어 강조 OCR 텍스트 서랍이 있는 Dowse 이미지 OCR 미리보기">
      <br><sub><b>이미지 미리보기 &amp; OCR 서랍</b> — 1%–800% 확대/이동 뷰어 및 일치 OCR 단어 강조</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Framed Sheet / Smoked Mica 테마 전환, 단축키, 시작 시 실행, 언어, 인덱스 저장 위치 설정이 포함된 Dowse 설정 패널">
      <br><sub><b>듀얼 테마 · 설정 &amp; 저장 위치 이전</b> — Framed Sheet / Smoked Mica 테마 실시간 전환, 단축키 재설정, 클라우드 제외 및 저장 경로 이전</sub>
    </td>
  </tr>
</table>

---

## 빠른 시작

### 1. Windows 설치 프로그램 (권장)

[최신 GitHub 릴리스](https://github.com/ltspace/dowse/releases/latest)에서 `dowse_*_x64-setup.exe`(`v1.3.0` 기준 `14.66 MiB`, `checksums.txt` 검증 지원)를 내려받아 실행한 뒤 `Alt+\``를 눌러 오버레이를 호출하세요.

설치 프로그램에는 **`dowse` CLI 사이드카가 기본 포함되어 사용자 `PATH`에 자동으로 등록되므로**, 설치 직후 어떤 터미널에서도 `dowse`와 `dowse mcp`를 바로 사용할 수 있습니다.

> [!NOTE]
> 현재 설치 프로그램에는 코드 서명이 되어 있지 않아 처음 실행 시 Windows SmartScreen 경고가 표시될 수 있습니다. **추가 정보** → **실행**을 눌러 진행하거나 각 릴리스와 함께 제공되는 `checksums.txt`의 SHA-256 해시로 파일을 검증하세요.

### 2. Cargo로 CLI 설치 (Rust 1.89+)

Git에서 최신 `v1.3.0` CLI를 바로 설치할 수 있습니다:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(참고: `crates.io`에는 현재 `v0.10.0`이 등록되어 있습니다. `v1.3.0` 기능을 사용하려면 Git 또는 로컬 체크아웃에서 설치하세요.)*

### 3. CLI 빠른 참조

```powershell
dowse index D:\docs                 # 크래시 안전 세대별 전체 인덱스 + OCR 구축
dowse add E:\projects               # 전체 재구축 없이 다른 루트 경로를 증분 추가
dowse search 限流                    # 전문 검색
dowse search '"精确短语"'            # 정확한 구문 검색
dowse status                        # 인덱스 경로, 문서 수, 루트 및 활성 규칙 확인
dowse rules show                    # 제외 디렉터리, 추가 확장자, 크기 제한, skip-cloud 확인
dowse rules set --skip-cloud true   # 로컬에 없는 클라우드 자리 표시자 건너뛰기(기본값: true)
dowse watch                         # 포그라운드 파일 감시 + 백그라운드 OCR 파이프라인
dowse mcp                           # stdio 기반 읽기 전용 MCP 서버 실행
```

<details>
<summary><b>소스에서 빌드 (Rust 1.89+ 및 Node.js LTS 필요)</b></summary>

Tauri 데스크톱 앱은 `dowse` CLI를 외부 사이드카(`crates/dowse-app/src-tauri/binaries/dowse-x86_64-pc-windows-msvc.exe`)로 번들링하므로 `npx tauri build` 전에 반드시 CLI 바이너리를 빌드하여 복사해야 합니다:

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# 1. CLI 사이드카를 빌드하고 Tauri externalBin 위치에 복사
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe

# 2. Tauri 2 + Svelte 5 오버레이 설치 프로그램 빌드
cd crates\dowse-app
npm install
npx tauri build
```

NSIS 설치 프로그램은 `target\release\bundle\nsis\` 경로에 생성됩니다.

</details>

---

## 검색 문법

데스크톱 오버레이, CLI, MCP 서버 모두 동일한 쿼리 엔진을 사용합니다:

| 문법 | 동작 | 예시 |
|---|---|---|
| 공백, `,`, `，` | 다중 검색어 AND (따옴표 안의 쉼표는 문자로 유지) | `quarterly budget`, `"dog", "cat"` |
| `"..."` | 정확한 구문 일치 | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | 본문 및 이미지 OCR 텍스트만 검색 (파일명 일치 제외) | `text:deadline`, `content:"dark mode"` |
| `path:` | 토큰화된 경로 일치 (파일명 또는 상위 폴더) | `path:reports`, `path:"my docs"` |
| `mtime:` | 수정 날짜 필터 (`>`, `>=`, `<`, `<=`; `YYYY-MM-DD` 또는 `YYYY-MM` UTC) | `mtime:>2026-01-01`, `mtime:<=2026-07` |
| `size:` | 파일 크기 필터 (`>`, `>=`, `<`, `<=`; `b`, `kb`, `mb`, `gb`) | `size:>10mb`, `size:<500kb` |
| `OR` / `-term` / `NOT` | 대문자 `OR` 논리합, `-term` 또는 대문자 `NOT term`으로 제외 | `path:a foo OR path:b bar`, `proposal -draft` |
| `ext:` | 단일 파일 확장자 필터링 | `deployment ext:md` |

## 오버레이 단축키

오버레이는 사용자 지정 창 크기(현재 모니터 작업 영역 내 안전하게 유지), 분할 창 비율, 최근 검색어 10개(검색창이 비어 있을 때 표시)를 기억합니다. 결과는 페이지당 50개씩 나누어 표시되며(`‹ 1 / N ›`), 항목을 마우스 오른쪽 버튼으로 클릭하면 파일 탐색기 스타일의 컨텍스트 메뉴가 열립니다.

| 단축키 | 동작 |
|---|---|
| `Alt+\`` | 오버레이 표시 / 숨기기 (설정에서 변경 가능) |
| `F11` (또는 최대화 버튼 / 제목 표시줄 더블클릭) | 창 최대화 / 복원 |
| `↑` / `↓` | 결과 선택 (첫/마지막 항목에서 50개 단위 페이지 경계 이동) |
| `Enter` | 파일 열기 (또는 선택된 최근 검색어 재실행) |
| `Ctrl+Enter` | 파일 탐색기에서 위치 열기 |
| `Ctrl+C` | 전체 파일 경로 복사 |
| `Delete` | 최근 검색 기록에서 선택된 항목 제거 |
| `Ctrl+P` / `Ctrl+S` | 파일 형식 필터(`전체` / `문서` / `코드` / `이미지`) / 정렬 순서 전환 |
| `Ctrl+D` | 현재 세션 동안 창 고정 / 고정 해제 |
| `Ctrl+,` / `Ctrl+/` | 설정(일반 및 인덱스 규칙) / 단축키 안내 열기 |
| `Esc` | 이미지 확대 뷰어 / 모달 / 메뉴 닫기 또는 오버레이 숨기기 |

---

## MCP 서버

`dowse mcp`는 `stdio`를 통해 **엄격한 읽기 전용** [Model Context Protocol](https://modelcontextprotocol.io) 서버를 실행합니다. 호출할 때마다 활성 세대의 리더를 다시 로드하고 설정된 `storage_dir`(`config.json` 또는 `DOWSE_INDEX_DIR`)를 동적으로 참조하므로 데스크톱 앱이나 `dowse watch`와 동시에 실행해도 쓰기 충돌이 발생하지 않습니다.

**Claude Code (한 줄 명령):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
```

**Claude Desktop / Cursor / 범용 MCP 클라이언트 (`mcpServers` JSON):**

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

| 도구 | 목적 | 주요 기능 |
|---|---|---|
| `search` | 로컬 인덱스 검색 | `query`, `limit`(`1..=100`), `offset`(`<= 10000`), 쉼표 구분 `ext`, `sort`(`relevance` / `mtime` / `size`), `total_hits` |
| `preview` | 문맥 발췌 및 메타데이터 | `«»` 강조가 포함된 약 1,500자 발췌문, 바이트 크기, `mtime_unix_ms`, `kind` |
| `read_file_chunk` | 스냅샷 페이지 단위 읽기 | `offset_chars` + `max_chars`(`1..=8000`)로 인덱싱된 스냅샷에서만 읽기 — 임의의 디스크 경로에 직접 접근하지 않음 |
| `index_status` | 인덱스 진단 정보 | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, 활성 규칙 |

---

## 지원 형식 및 제한 사항

- **일반 텍스트 및 소스 코드 (내장 37개 확장자 + `extra_text_exts`)**: `txt`, `md`, `markdown`, `log`, `csv`, `tsv`, `json`, `toml`, `yaml`, `yml`, `ini`, `cfg`, `conf`, `xml`, `html`, `htm`, `sql`, `sh`, `ps1`, `bat`, `rs`, `py`, `go`, `java`, `js`, `ts`, `jsx`, `tsx`, `c`, `h`, `cpp`, `hpp`, `cs`, `rb`, `php`, `lua`, `vue`. 인코딩은 `chardetng`로 자동 감지됩니다(UTF-8 BOM 및 레거시 중국어 **GBK** 문서 완벽 지원).
- **문서**:
  - **PDF (`.pdf`)** — `pdf-extract`를 통해 내장 텍스트 레이어만 추출합니다 *(이미지만 포함된 스캔 PDF의 페이지별 OCR은 지원하지 않음)*.
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — 스트리밍 XML 추출 지원 *(구형 바이너리 `.doc` / `.xls` / `.ppt` 및 암호화된 파일은 미지원)*.
- **이미지 (오프라인 OCR)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`(파일당 최대 `20 MB`)를 `Windows.Media.Ocr`(`TryCreateFromUserProfileLanguages`)로 로컬 인식합니다. `zh-Hans` 언어 팩으로 중영 혼용 스크린샷도 오프라인으로 처리합니다.
- **기본 보호 규칙**: `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, `.`으로 시작하는 숨김 디렉터리, `20 MB` 초과 파일(설정 가능), 로컬에 다운로드되지 않은 클라우드 자리 표시자(OneDrive / iCloud / Synology Drive)를 자동으로 건너뜁니다.

---

## 성능 지표

| 항목 | 측정 결과 | 측정 범위 |
|---|---|---|
| **Windows 설치 프로그램 (`v1.3.0`)** | **14.66 MiB** (`15,374,023` 바이트) | 배포된 `dowse_1.3.0_x64-setup.exe` (데스크톱 앱 + CLI/MCP 사이드카 포함) |
| **텍스트 인덱스 구축 (10,000개 파일 / 437.7 MB)** | **10.0–10.6 s** | 검증된 CLI 기준선 (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **텍스트 + OCR 구축 (15,100개 파일, 이미지 5,100장 포함)** | **약 46.6 s** (단일 패스) | 이미지 5,100장 모두 인라인 OCR 완료(별도 2차 패스 없음) |
| **검색 지연 시간 (15,100건 인덱스)** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | 단일 단어, 중/영문 구문, 다중어 AND, `ext:`, 결과 없음 쿼리 전반 |
| **전체 말뭉치 인덱싱 중 최대 메모리 사용량** | **약 327 MB** | 15,100건 전체 말뭉치 구축 중 측정된 피크 워킹 셋 |

> [!NOTE]
> 위 말뭉치 벤치마크는 스키마 `v6`(결정론적 자동완성 필드), 세대별 원자적 재구축 및 `v1.3.0` 인메모리 WinRT OCR 스트림 도입 이전인 `dowse v0.7.0` CLI 기준선(2026-07-12, Intel Core i7-13700K / 64 GB RAM)에서 측정된 결과입니다.

---

## 개인정보 보호

인덱스와 설정은 오직 사용자의 PC에만 저장됩니다(기본값 `%LOCALAPPDATA%\dowse\data`, 설정에서 다른 로컬 폴더로 변경 가능). 네트워크 요청이나 텔레메트리는 전혀 없으며 리소스 모니터나 방화벽으로 직접 확인할 수 있습니다. 모든 릴리스에는 무결성 검증을 위한 `checksums.txt`(SHA-256)가 제공됩니다. 자세한 내용은 [PRIVACY.md](PRIVACY.md)를 참고하세요.

## 기술 스택

Rust (2024 edition) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba · chardetng · Tauri 2 · Svelte 5 · `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## 기여 및 라이선스

기여, 버그 제보, 아이디어 제안 모두 환영합니다 — 자세한 내용은 [CONTRIBUTING.md](CONTRIBUTING.md)를 확인하세요.

## 라이선스

[MIT](LICENSE-MIT) 또는 [Apache-2.0](LICENSE-APACHE) 이중 라이선스 중 선택할 수 있습니다.

---

<p align="center">
  dowse가 필요한 파일을 더 빠르게 찾는 데 도움이 되었다면 GitHub에서 ⭐를 누르거나 <a href="https://github.com/ltspace/dowse/issues">피드백을 남겨 주세요</a>.
</p>
