[English](../../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | 한국어 | [Español](README.es.md) | [Italiano](README.it.md)

<p align="center">
  <img src="../../crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="dowse 로고">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>PDF, 스캔 계약서, 코드, 스크린샷 속 텍스트까지 파일명처럼 빠르게 — 약 15 MB, 100% 오프라인, 사람과 AI 에이전트를 위한 Windows 검색기.</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>v1.4.0 다운로드 (~15 MB)</strong></a> ·
  <a href="https://lter.space/dowse/en/">웹사이트</a> ·
  <a href="https://lter.space/dowse/en/guide/">사용자 가이드</a> ·
  <a href="#30초-빠른-시작">MCP 설정</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="최신 릴리스"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="총 다운로드"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="GitHub stars"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="CI 상태"></a>
  <a href="#개인정보-보호-및-라이선스"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="라이선스"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="플랫폼: Windows">
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Glama MCP 서버 점수"></a>
</p>

<p align="center">
  <img src="../screenshots/demo.gif" alt="Dowse 라이브 데모: 타이핑 즉시 검색, 구문 강조 코드 미리보기, 이미지 OCR 확대 뷰어, 설정 패널">
</p>

---

## 30초 빠른 시작

### 데스크톱 앱 (어디서나 `Alt+\``)

1. **[최신 릴리스](https://github.com/ltspace/dowse/releases/latest)**에서 `dowse_*_x64-setup.exe`(약 `15 MB`)를 받아 설치합니다.
2. **`Alt+\``**를 눌러 오버레이를 열고 **Desktop / Documents / Downloads**를 원클릭 선택하거나 원하는 폴더를 추가합니다.
3. 설치 시 **`dowse` CLI와 `dowse mcp`가 사용자 `PATH`에 자동 등록**되어 터미널과 AI 클라이언트에서 바로 쓸 수 있습니다.

> [!NOTE]
> 현재 코드 서명이 없어 첫 실행 시 SmartScreen 경고가 뜨면 **추가 정보 → 실행**을 누르거나 `checksums.txt`로 SHA-256 해시를 검증하세요.

### 한 줄로 AI 에이전트 연결 (`dowse mcp`)

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

<details>
<summary><b>Cursor / Claude Desktop JSON · Cargo 설치 · 소스 빌드</b></summary>

**Cursor / Claude Desktop (`mcpServers` JSON):**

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

**Cargo로 CLI 설치 (Rust 1.89+):**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(참고: `crates.io`는 현재 `v0.10.0`입니다. 최신 기능은 Git에서 설치하세요.)*

**소스에서 빌드 (Rust 1.89+ & Node.js LTS):**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## 왜 Dowse인가? 런처와 로컬 벡터 RAG가 못 하는 3가지

### 1. ~15 MB · 모델 용량 `0 B`로 스크린샷과 스캔 PDF까지 오프라인 OCR

날짜로만 저장된 오류 스크린샷이나 텍스트 층이 없는 도장 찍힌 스캔 계약서도 바로 검색됩니다. Windows 내장 `Windows.Data.Pdf` + `Windows.Media.Ocr`를 백그라운드에서 실행하며(파일당 최대 25페이지), **GB급 AI 모델도 Copilot+ NPU도 네트워크 업로드도 필요 없습니다.**

<p align="center">
  <img src="../screenshots/demo-ocr-pdf.gif" alt="오프라인 OCR로 Slack 스크린샷의 ERR_TAX_403을 찾고 관련 PDF로 바로 이동하는 데모">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../screenshots/ocr-preview.png" alt="1%-800% 이미지 확대 뷰어와 일치어 강조 OCR 서랍">
      <br><sub><b>1%–800% 줌 뷰어 &amp; OCR 서랍</b> — 작은 글씨도 확대 확인 후 바로 복사</sub>
    </td>
    <td width="50%" align="center">
      <img src="../screenshots/settings.png" alt="3탭 Dowse 설정 패널">
      <br><sub><b>3탭 설정 (<code>Ctrl+,</code>)</b> — 실시간 테마·에디터 선택·다중 루트 &amp; 1클릭 MCP</sub>
    </td>
  </tr>
</table>

### 2. `Alt+\``로 `<15 ms` 전문 검색, 원하는 에디터의 정확한 줄로 직행

중국어 병음 파일명(`baoxiao`, `bxgf`), 한중영 텍스트, 구형 GBK 문서를 즉시 찾고 `Alt+↑/↓`로 파일 내 일치 지점을 건너뜁니다. 정확한 PDF `Page N` 또는 구문 강조 `Line N` 배지에서 **`Ctrl+Shift+Enter`**를 누르면 **원하는 에디터**(VS Code, Antigravity IDE, Cursor, Windsurf, Trae, Zed, Sublime Text, Notepad++, JetBrains IDE 또는 사용자 지정 앱)의 `file:line`이 바로 열립니다.

`.gitignore` / `.dowseignore` 준수, 대용량 CSV·로그의 **앞부분 32 KB만 인덱싱**, 클라우드 자리 표시자 건너뛰기, 4종 내장 JSON 프리셋 및 `dowse inspect` 사전 점검으로 코드 워크스페이스도 깔끔하게 유지합니다.

<p align="center">
  <img src="../screenshots/hero.png" alt="실시간 검색 결과, 구문 강조 미리보기, 일치 이동기, 에디터 줄 점프 배지를 보여주는 Dowse 오버레이">
</p>

### 3. 1 GB 임베딩도 시크릿 유출도 없는 AI 에이전트용 로컬 멀티모달 메모리

디스크 전체를 무작정 `grep`하거나 1 GB 로컬 벡터 DB를 띄울 필요가 없습니다. `dowse mcp`를 연결하면 에이전트가 이런 요청을 바로 처리합니다:

- *"방금 찍은 오류 스크린샷 보고 코드 고쳐줘."* (`3.25 ms` `recent_files` 타임라인 + 인라인 OCR)
- *"이 워크스페이스에서 rate-limiter PDF 문서랑 구현 코드 찾아줘."* (`<10 ms` RRF `multi_search` + `first_line`/`first_page` 및 `char_offset` 앵커 읽기)
- *"이번 주 수정한 문서들로 주간 보고서 초안 써줘."* (내장 `weekly-work-digest` 프롬프트)

**실제 워크스페이스 AI 에이전트 벤치마크** *(26개 저장소 · 9,911개 문서 · 96.2 MB 인덱스 · `dowse mcp` stdio 웜 호출 중앙값)*:

| 에이전트 작업 | Dowse 미사용 (PowerShell / `grep`) | `dowse mcp` 사용 | 체감 효과 |
|---|---|---|---|
| **단일 저장소 검색** *(Rust+Node 1개)* | `25,932 ms` (필터링 `Get-ChildItem -Recurse`; 단순 재귀는 첫 파일 전 `23.2 s` 멈춤) | **`5.76 ms`** *(26개 저장소 전체 동시 검색 · `1,740 B` / ~394 tok; 콜드 CLI `88.6 ms`)* | **약 4,500배 빠름** |
| **25–26개 저장소 횡단 검색** | `4,789 ms` (`git grep` 루프 · 정렬 없는 원시 줄 `3,857 B` · 미추적/문서 누락) | **`5.76 ms`** *(MCP 1회 · BM25 Top 5 + `first_line` · `1,740 B`)* | **약 830배 빠름 · 컨텍스트 절반 이하** |
| **다국어 · 유의어 병렬 검색** *(3개 쿼리)* | `3+`회 도구 호출 + 직접 중복 제거 | **`76.13 ms`** *(`multi_search` RRF 1회 · `2,178 B` / ~502 tok)* | **3+턴 → 1회 호출** |
| **압축된 PDF 본문 검색** | `28.1 ms` · **0건** *(grep은 PDF 스트림 인식 불가)* | **`3.48 ms`** *(`first_page: 1` + 발췌 · `565 B` / ~105 tok)* | **0건 → 즉시 페이지 앵커** |
| **스크린샷 230장 OCR** *(261 MB)* | `14,713 ms` · **0건** *(비전 모델 전송 시 ~200k+ 토큰 소모)* | **`4.63 ms`** *(오프라인 OCR 발췌 · `810 B` / ~138 tok · 업로드 0)* | **약 3,170배 빠름 · 토큰 99.9%+ 절감** |

> Windows에서 PowerShell 재귀 멈춤을 끝내고, `first_line` / `first_page` 앵커로 낭비되는 토큰을 줄이며, PDF와 스크린샷 사각지대를 100% 오프라인으로 열어줍니다.

**엄격한 읽기 전용 & 기본 보안:** `read_file_chunk`는 인덱싱된 스냅샷만 읽으며, 내장 **시크릿 방화벽**이 `.env*`(`.env.example` 허용), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate`, 개인키(`*.pem`, `*.key`, `id_rsa`)를 인덱싱 단계에서 차단합니다.

---

## 한눈에 보는 비교

| 비교 항목 | dowse | Everything | Windows Search | 로컬 벡터 RAG / 원시 grep |
|---|---|---|---|---|
| **오픈 소스 & 텔레메트리 제로** | ✅ `MIT / Apache-2.0` | ❌ 비공개 프리웨어 | ❌ OS 내장 | ✅ 방식에 따라 다름 |
| **영구 문서 전문 인덱스** | ✅ Tantivy BM25 (`<15 ms`) | ⚠️ 1.4 요청 시 / 1.5α RAM | ⚠️ IFilter 의존 | ⚠️ 느리거나 수 GB 모델 |
| **스크린샷 & 스캔 PDF OCR** | ✅ WinRT 내장 (`0 B` 추가) | ❌ 네이티브 OCR 없음 | ❌ 거의 불가 | ❌ 별도 OCR 파이프라인 필요 |
| **단축키 오버레이 & 에디터 점프** | ✅ `Alt+\`` + 에디터 선택 가능 | ⚠️ 파일명만 | ⚠️ `Win` 키 UI | ❌ CLI / API 전용 |
| **AI MCP & 시크릿 방화벽** | ✅ 6도구 RRF MCP + `.env*` 차단 | ❌ `es` CLI만 | ❌ 없음 | ❌ 시크릿 노출 / GPU 소모 |
| **설치 크기** | ✅ **약 15 MB** | ✅ 초경량 | ✅ OS 기본 | ❌ 1 GB+ 모델 및 런타임 |

---

## 상세 레퍼런스 (펼쳐서 보기)

<details>
<summary><b>단축키 및 검색 문법</b></summary>

| 단축키 | 동작 |
|---|---|
| `Alt+\`` | 오버레이 표시 / 숨기기 (설정에서 변경 가능) |
| `Ctrl+Shift+Enter` (또는 줄 배지 클릭) | 설정된 에디터에서 `file:line` 바로 열기 |
| `Alt+↑` / `Alt+↓` | 파일 내 다중 일치 구간(`1 / N`) 이동 |
| `↑` / `↓` / `Enter` | 항목 선택(50개 페이지 자동 이동) / 기본 앱 열기 |
| `Ctrl+Enter` / `Ctrl+C` | 파일 탐색기에서 열기 / 전체 경로 복사 |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | 형식 필터(`전체`/`문서`/`코드`/`이미지`) / 정렬 / 항상 위 고정 |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | 최대화 / 설정 / 단축키 안내 / 닫기 또는 숨기기 |

**검색 문법 (데스크톱 · CLI · MCP 공통):**

| 문법 | 기능 | 예시 |
|---|---|---|
| 공백, `,`, `，` | 다중 키워드 AND (따옴표 내 쉼표 유지) | `quarterly budget`, `"dog", "cat"` |
| `"..."` | 정확한 구문 일치 | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | 본문 및 OCR 텍스트만 검색 | `text:deadline`, `content:"dark mode"` |
| `path:` / `ext:` | 경로 필터링 / 확장자 지정 | `path:reports ext:md` |
| `mtime:` / `size:` | 수정 날짜 및 파일 크기 (`b`/`kb`/`mb`/`gb`) | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-term` / `NOT` | 대문자 `OR` 논리합 / 단어 제외 | `a OR b`, `proposal -draft` |
| 중국어 병음 | 파일명 전체 병음 및 초성 매칭 | `bxgf`, `baoxiao`, `yinhang` |

</details>

<details>
<summary><b>CLI 빠른 참조, 프리셋 &amp; 지원 형식</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # 드라이런 점검: 인덱싱 전 규모와 대용량 파일 예측
dowse add E:\projects --gitignore true --ocr false  # 루트별 .gitignore / OCR 지정 증분 추가
dowse index D:\docs                                 # 크래시 안전 세대별 전체 재구축 + OCR
dowse roots list                                    # 등록된 루트별 .gitignore / OCR 정책 조회 및 변경
dowse rules preset list                             # code-workspace / docs-archive / hybrid / minimal-clean
dowse rules preset apply code-workspace             # 내장 프리셋 적용 또는 JSON 내보내기/가져오기
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse search 'text:限流 ext:md,rs'                   # 터미널 검색
dowse status                                        # 인덱스 경로, 문서 수, 루트 및 활성 규칙 확인
dowse watch                                         # 포그라운드 파일 감시 + 백그라운드 OCR
dowse mcp                                           # 읽기 전용 stdio MCP 서버 시작
```

- **지원 형식**: PDF(내장 텍스트 + 최대 25페이지 스캔 OCR), Office Open XML(`docx`/`xlsx`/`pptx`, 32 MB/96 MB zip 폭탄 제한), `.ipynb` 셀(base64 이미지 제외), 78종 코드/셰이더/설정 확장자, 확장자 없는 `Dockerfile`/`Makefile`/`Justfile`, `chardetng` UTF-8 BOM & **GBK** 자동 감지, PNG/JPG/WebP/BMP 오프라인 OCR.
- **기본 보호**: `.git`, `node_modules`, `target`, `.venv`, `__pycache__`, `.gitignore`/`.dowseignore` 일치 항목, `exclude_exts`, 상한 초과 텍스트(기본 32 KB 앞부분만), 클라우드 자리 표시자, `.env*`/개인키 자동 제외.

</details>

<details>
<summary><b>MCP 6개 도구 및 성능 벤치마크</b></summary>

| 도구 | 용도 | 주요 기능 |
|---|---|---|
| `multi_search` | 병렬 동의어 검색 | `<10 ms`에 1~10개 쿼리 RRF(`k=60`) 융합, `exclude_ext`/`exclude_path`, `first_line`/`first_page` |
| `recent_files` | 무키워드 타임라인 | `"30m"`/`"24h"`/`"7d"` 변경 파일, `kind="image"`/`"text"`, 인라인 OCR/본문 발췌 |
| `search` | 결정론적 BM25 | `path_prefix`, `exclude_path`, `ext`/`exclude_ext`, 정렬, `first_line`/`first_page` |
| `preview` | 앵커 문맥 미리보기 | `«»` 강조 창 및 PDF `page`, 코드 `line`, Unicode `char_offset` |
| `read_file_chunk` | 스냅샷 읽기 | `offset_chars` + `max_chars`(`1..=8000`)로 인덱싱된 내용만 안전하게 열람 |
| `index_status` | 상태 진단 | 문서 수, 등록 루트, 디스크 크기 및 활성 방화벽/제외 규칙 |

내장 프롬프트 (`Ctrl+,` → `AI / MCP`): `inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`.

| 지표 | 측정 결과 | 비고 |
|---|---|---|
| **Windows 설치 프로그램 (`v1.4.0`)** | **약 15 MB** (번들 모델 `0 B`) | NSIS 설치 파일 (앱 + CLI/MCP 포함) |
| **대화형 · MCP 지연 시간** | **어휘 `<15 ms`** · **RRF `<10 ms`** | 로컬 Tantivy 스냅샷 (`k=60`) |
| **CLI 텍스트 구축 (10,000건 / 437.7 MB)** | **10.0–10.6 s** | `v0.7.0` 기준선 (i7-13700K / 64 GB RAM) |
| **CLI 텍스트 + OCR (15,100건, 5,100장)** | **~46.6 s** (피크 **~327 MB**) | 스키마 `v6`·세대별 재구축 이전 단일 패스 기준 |

</details>

---

## 개인정보 보호 및 라이선스

인덱스와 설정은 사용자 PC(`%LOCALAPPDATA%\dowse\data`, 설정에서 이전 가능)에만 저장되며 네트워크 요청이나 텔레메트리가 전혀 없습니다. 자세한 내용은 [PRIVACY.md](../PRIVACY.md)를 확인하세요.

기여는 언제든 환영합니다([CONTRIBUTING.md](../../.github/CONTRIBUTING.md)). [MIT](../../LICENSE-MIT) 또는 [Apache-2.0](../../LICENSE-APACHE) 이중 라이선스로 배포됩니다.

---

<p align="center">
  dowse가 작업 효율을 높여주었다면 GitHub에서 ⭐을 누르거나 <a href="https://github.com/ltspace/dowse/issues">피드백을 공유</a>해 주세요.
</p>
