[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | 한국어 | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse 로고">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Windows용 로컬 전문 검색 · 스캔 PDF &amp; 스크린샷 OCR — 약 15 MB, 100% 오프라인, 단축키 하나로 즉시 호출.</strong><br>
  파일 이름(중국어 병음 포함), PDF(텍스트 없는 스캔본 포함) 및 Office 문서, 75종 이상의 소스 코드, 스크린샷 속 텍스트를 밀리초 단위로 검색하고 에디터 일치 줄로 바로 이동하거나, 읽기 전용 MCP 서버로 AI 코딩 에이전트에 로컬 멀티모달 메모리를 연결하세요.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>v1.4.0 다운로드</strong></a> ·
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
| 파일명, 병음 및 즉시 검색 | ✓ (중국어 전체 병음 및 초성 지원) | ✓ (가장 빠른 MFT 파일명 인덱스) | ✓ | ✓ | ✓ |
| 영구 문서 전문 인덱스 | ✓ (디스크 Tantivy BM25: PDF, Office, `.ipynb`, 75+ 코드) | 1.4: 요청 시 스캔 · 1.5α: 선택적 인메모리 (~1 GB 범위 권장) | ✓ (폭넓은 형식 지원) | 인덱싱 폴더 및 IFilter에 의존 | ✓ (Java / C+SQLite 또는 ES) |
| 오프라인 스크린샷 & 스캔 PDF OCR | ✓ (내장 `Windows.Data.Pdf` + `Windows.Media.Ocr`, 모델 번들 0 B) | ✗ (네이티브 OCR 없음) | 별도 OCR 빌드 | OS / 버전에 따라 다름 | DocFetcher: ✗ · sist2: 선택적 Tesseract |
| 중국어 단어 분리 & GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (리터럴 / 부분 문자열) | ✓ | 제한적 | DocFetcher: 제한적 · sist2: trigram |
| 전역 오버레이 & 에디터 줄 점프 | ✓ (`Alt+\`` + `Page`/`Line` 스테퍼 + Cursor/VS Code 줄 점프) | ✓ (파일명 창) | ✗ (일반 창) | ✓ (`Win` 키) | ✗ (Java 창 / 웹 UI) |
| 내장 AI MCP 서버 + CLI | ✓ (`dowse mcp`: RRF `multi_search`, `recent_files`, 시크릿 방화벽 + CLI) | CLI (`es`), 내장 MCP 없음 | ✗ | ✗ | sist2: CLI/웹 지원, MCP 없음 |
| 클라우드 & 시크릿 보호 | ✓ (클라우드 자리 표시자 제외 + `.env*` 및 개인키 차단) | 메타데이터만 조회해 안전 | 설정에 따라 다름 | OS 관리 | ✗ (클라우드 파일 자동 다운로드 유발 가능) |
| Windows 설치 크기 / 환경 | ✓ (Rust + Tauri 2, 약 `15 MB`) | ✓ (초경량 C/C++) | OCR 팩 포함 시 용량 큼 | OS 내장 | Java VM / Linux 중심 (웹 UI 또는 Docker) |

**다른 도구와의 역할 분담:**

- **런처(`Listary`, `Flow Launcher`, `Raycast for Windows`)를 보완**: 런처는 앱 실행과 클립보드, 플러그인에 강점이 있는 반면 `dowse`는 영구적인 디스크 전문·스캔 PDF·스크린샷 OCR 인덱스와 파일 내 일치 구간 이동(`Alt+↑/↓`), Cursor / VS Code 줄 번호 바로 열기(`Ctrl+Shift+Enter`)를 담당합니다.
- **1 GB 로컬 벡터 RAG 및 원시 `filesystem` MCP(`ripgrep-all`, Python/Ollama RAG)보다 가볍고 안전**: `rga`는 매번 PDF를 다시 스캔하고 벡터 RAG는 GB 단위 임베딩 모델과 GPU/RAM을 요구합니다. `dowse`는 약 `15 MB` 네이티브 바이너리 하나로 `<10 ms` RRF 동의어 융합(`multi_search`), 무키워드 타임라인(`recent_files`), `char_offset` 앵커 읽기를 사람(`Alt+\``)과 AI 에이전트(`dowse mcp`) 모두에게 제공합니다.

---

## 주요 기능

| | |
|---|---|
| 🔍 **즉시 타이핑 및 병음 파일명 검색** | 접두사·CJK 문자 재현율·BM25 순위화와 함께 본문 인덱스 비대화 없이 중국어 파일명 전체 병음 및 이니셜 검색(`baoxiao`, `bxgf`, `yinhang` / `xingdong` 등 다음자 포함) 지원 |
| 📄 **폭넓은 문서·노트북 & 75+ 코드 형식** | PDF, DOCX/XLSX/PPTX(32 MB/96 MB zip 폭탄 메모리 제한), `.ipynb` Jupyter 셀(base64 이미지 노이즈 제외), 75종 이상의 최신 코드/셰이더/설정 확장자(`.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl` 등) 및 확장자 없는 `Dockerfile` / `Makefile` / `Justfile` 지원 |
| 🖼️ **스크린샷 & 스캔 PDF 오프라인 OCR** | `Windows.Data.Pdf` + `Windows.Media.Ocr`를 통해 PNG/JPG/WebP/BMP 이미지와 텍스트 레이어가 없는 **스캔 PDF**(도장 찍힌 계약서, 영수증, 공문 등 파일당 최대 25페이지)를 추가 모델 용량 0 B로 로컬 인식; 1%–800% 줌/팬 뷰어와 강조 OCR 서랍 제공 |
| 🎯 **파일 내 일치 이동 & 에디터 줄 점프** | 긴 문서 내 여러 일치 지점을 `1 / N` 또는 `Alt+↑/↓`로 이동하며 정확한 PDF `Page 14` 및 구문 강조 코드 `Line 86` 배지를 확인하고, `Ctrl+Shift+Enter`(또는 줄 배지 클릭)로 **Cursor / VS Code**의 `file:line`으로 바로 점프 |
| 🪟 **다중 루트 관리 & 듀얼 테마** | 첫 실행 시 `Desktop / Documents / Downloads` 원클릭 빠른 선택, 3탭 `Ctrl+,` 설정 내 다중 폴더 관리, 창 위치 및 고정 상태 기억, `Framed Sheet`(라이트) / `Smoked Mica`(다크) 테마 실시간 전환 |
| 🛡️ **시크릿 방화벽, 클라우드 보호 & 원자적 재구축** | `.env*`(`.env.example` 허용), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, 개인키(`*.pem`, `*.key`, `id_rsa`)를 인덱싱 단계에서 자동 차단하고 OneDrive / iCloud / Synology 클라우드 자리 표시자를 기본 제외; 세대별 원자적 재구축 및 `복사 → 검증 → 전환` 저장소 이전 지원 |
| 🤖 **멀티모달 메모리 & 타임라인 MCP** | 읽기 전용 `stdio` MCP로 `multi_search`(RRF `k=60`), `recent_files`(`"30m"`/`"24h"`/`"7d"`), 앵커 점프 `preview` + `read_file_chunk`, 3개 내장 프롬프트 및 `AI / MCP` 탭 원클릭 설정 제공 |
| 🔒 **로컬 우선 & 텔레메트리 제로** | 인덱스는 내 디스크에만 저장되며 네트워크 요청과 백그라운드 텔레메트리 없이 릴리스별 SHA-256 `checksums.txt` 제공 |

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

[최신 GitHub 릴리스](https://github.com/ltspace/dowse/releases/latest)에서 `dowse_*_x64-setup.exe`(`v1.4.0` 기준 약 `15 MB`, `checksums.txt` 검증 지원)를 내려받아 실행한 뒤 `Alt+\``를 눌러 오버레이를 호출하세요.

설치 프로그램에는 **`dowse` CLI 사이드카가 기본 포함되어 사용자 `PATH`에 자동으로 등록되므로**, 설치 직후 어떤 터미널에서도 `dowse`와 `dowse mcp`를 바로 사용할 수 있습니다.

> [!NOTE]
> 현재 설치 프로그램에는 코드 서명이 되어 있지 않아 처음 실행 시 Windows SmartScreen 경고가 표시될 수 있습니다. **추가 정보** → **실행**을 눌러 진행하거나 각 릴리스와 함께 제공되는 `checksums.txt`의 SHA-256 해시로 파일을 검증하세요.

### 2. Cargo로 CLI 설치 (Rust 1.89+)

Git에서 최신 `v1.4.0` CLI를 바로 설치할 수 있습니다:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(참고: `crates.io`에는 현재 `v0.10.0`이 등록되어 있습니다. `v1.4.0` 기능을 사용하려면 Git 또는 로컬 체크아웃에서 설치하세요.)*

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
| `Alt+↑` / `Alt+↓` | 현재 문서 또는 코드 내 여러 일치 구간(`1 / N`) 이동 |
| `Enter` | 파일 열기 (또는 선택된 최근 검색어 재실행) |
| `Ctrl+Shift+Enter` (또는 줄 배지 클릭) | **Cursor** 또는 **VS Code**에서 해당 `file:line`으로 바로 열기 |
| `Ctrl+Enter` | 파일 탐색기에서 위치 열기 |
| `Ctrl+C` | 전체 파일 경로 복사 |
| `Delete` | 최근 검색 기록에서 선택된 항목 제거 |
| `Ctrl+P` / `Ctrl+S` | 파일 형식 필터(`전체` / `문서` / `코드` / `이미지`) / 정렬 순서 전환 |
| `Ctrl+D` | 창 항상 위 고정 / 고정 해제 |
| `Ctrl+,` / `Ctrl+/` | 3탭 설정(`일반` / `인덱스 및 규칙` / `AI / MCP`) / 단축키 안내 열기 |
| `Esc` | 이미지 확대 뷰어 / 모달 / 메뉴 닫기 또는 오버레이 숨기기 |

---

## MCP 서버

`dowse mcp`는 `stdio`를 통해 **엄격한 읽기 전용** [Model Context Protocol](https://modelcontextprotocol.io) 서버를 실행하여, 1 GB 로컬 벡터 모델이나 원시 `filesystem` MCP 없이도 코딩 에이전트에 문서·스캔 PDF·코드·최근 스크린샷을 아우르는 멀티모달 메모리와 타임라인을 제공합니다. 설정의 `AI / MCP` 탭에서 원클릭으로 설정을 복사할 수 있으며, 3개의 내장 프롬프트(`inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`)를 기본 탑재하고 있습니다.

**Claude Code & Codex (한 줄 명령):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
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
| `multi_search` | RRF 병렬 동의어 융합 | LLM이 확장한 3~8개 다국어/동의어 쿼리를 `<10 ms`에 병렬 실행 후 `RRF (k=60)`로 순위 융합 (임베딩 모델 불필요) |
| `recent_files` | 무키워드 작업 타임라인 | `"30m"`, `"24h"`, `"7d"` 내 수정된 파일 조회(`kind="image"`, `ext`, `path_prefix` 필터 및 인라인 OCR/본문 발췌 포함) |
| `search` | 결정론적 BM25 전문 검색 | `query`, `path_prefix`(정확한 폴더 경계), 쉼표 구분 `ext`, `sort`(`relevance` / `mtime` / `size`), `limit` / `offset`, `total_hits` |
| `preview` | 앵커 기반 일치 구간 미리보기 | `«»` 강조 일치 창과 정확한 PDF `page`, 코드 `line`, Unicode `char_offset` 반환 |
| `read_file_chunk` | 스냅샷 앵커 점프 읽기 | `offset_chars` + `max_chars`(`1..=8000`)로 목표 페이지로 곧장 점프하여 불필요한 컨텍스트 토큰 약 90% 절감 (미인덱싱 디스크 경로 접근 불가) |
| `index_status` | 인덱스 및 방화벽 진단 | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, 제외 규칙 및 시크릿 방화벽 상태 |

---

## 지원 형식 및 제한 사항

- **일반 텍스트, 설정, 셰이더 및 소스 코드 (내장 75종 이상 확장자 + 확장자 없는 개발 파일 + `extra_text_exts`)**: `.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl` 등 78종 확장자와 `Dockerfile` / `Makefile` / `Justfile` 등 확장자 없는 개발 파일 지원. 인코딩은 `chardetng`로 자동 감지됩니다(UTF-8 BOM 및 레거시 중국어 **GBK** 완벽 지원).
- **문서 및 노트북**:
  - **PDF (`.pdf`)** — 내장 텍스트 레이어를 페이지별로 추출(`Page N` 보존)하며, 텍스트가 없는 **이미지 전용 스캔 PDF**(도장 찍힌 계약서, 영수증 등 파일당 최대 **25페이지**)는 백그라운드에서 `Windows.Data.Pdf` + `Windows.Media.Ocr`로 자동 오프라인 OCR 처리합니다(추가 모델 용량 0 B).
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — zip 폭탄 메모리 상한(항목당 32 MB / 아카이브당 96 MB)이 적용된 스트리밍 XML 추출 *(구형 바이너리 `.doc` / `.xls` / `.ppt` 및 암호화 파일은 제외)*.
  - **Jupyter Notebook (`.ipynb`)** — base64 이미지 출력 노이즈를 건너뛰고 `code` 및 `markdown` 셀만 깔끔하게 추출.
- **이미지 (오프라인 OCR)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`(최대 `20 MB`)를 `Windows.Media.Ocr`로 로컬 인식합니다.
- **기본 보호 규칙 및 시크릿 방화벽**: `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, `.` 숨김 폴더, `20 MB` 초과 파일, 로컬에 없는 클라우드 자리 표시자를 자동으로 건너뛰며, `.env*`(`.env.example` 허용), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, 개인키(`*.pem`, `*.key`, `id_rsa`)의 인덱싱을 차단합니다.

---

## 성능 지표

| 항목 | 측정 결과 | 측정 범위 |
|---|---|---|
| **Windows 설치 프로그램 (`v1.4.0`)** | **약 15 MB** (`v1.3.0` 실측 `14.66 MiB`, 번들 모델 `0 B`) | `dowse_*_x64-setup.exe` (데스크톱 앱 + CLI/MCP 사이드카 포함) |
| **대화형 검색 및 MCP 지연 시간** | **어휘 검색 `<15 ms`** · **RRF 융합 `<10 ms`** | 로컬 Tantivy 스냅샷 기반 타이핑 검색 및 `multi_search`(`RRF, k=60`) |
| **텍스트 인덱스 구축 (10,000개 파일 / 437.7 MB)** | **10.0–10.6 s** | 검증된 CLI 기준선 (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **텍스트 + OCR 구축 (15,100개 파일, 이미지 5,100장 포함)** | **약 46.6 s** (단일 패스) | 이미지 5,100장 모두 인라인 OCR 완료(별도 2차 패스 없음) |
| **전체 말뭉치 인덱싱 중 최대 메모리 사용량** | **약 327 MB** | 15,100건 전체 말뭉치 구축 중 측정된 피크 워킹 셋 |

> [!NOTE]
> 위 말뭉치 벤치마크는 스키마 `v6`(결정론적 자동완성 필드), 세대별 원자적 재구축 및 `v1.3.0` 인메모리 WinRT OCR 스트림 도입 이전인 `dowse v0.7.0` CLI 기준선(2026-07-12, Intel Core i7-13700K / 64 GB RAM)에서 측정된 결과입니다.

---

## 개인정보 보호

인덱스와 설정은 오직 사용자의 PC에만 저장됩니다(기본값 `%LOCALAPPDATA%\dowse\data`, 설정에서 다른 로컬 폴더로 변경 가능). 네트워크 요청이나 텔레메트리는 전혀 없으며 리소스 모니터나 방화벽으로 직접 확인할 수 있습니다. 모든 릴리스에는 무결성 검증을 위한 `checksums.txt`(SHA-256)가 제공됩니다. 자세한 내용은 [PRIVACY.md](PRIVACY.md)를 참고하세요.

## 기술 스택

Rust (2024 edition) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba & pinyin · chardetng · Tauri 2 · Svelte 5 · `Windows.Data.Pdf` & `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## 기여 및 라이선스

기여, 버그 제보, 아이디어 제안 모두 환영합니다 — 자세한 내용은 [CONTRIBUTING.md](CONTRIBUTING.md)를 확인하세요.

## 라이선스

[MIT](LICENSE-MIT) 또는 [Apache-2.0](LICENSE-APACHE) 이중 라이선스 중 선택할 수 있습니다.

---

<p align="center">
  dowse가 필요한 파일을 더 빠르게 찾는 데 도움이 되었다면 GitHub에서 ⭐를 누르거나 <a href="https://github.com/ltspace/dowse/issues">피드백을 남겨 주세요</a>.
</p>
