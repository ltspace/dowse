[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | Italiano

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logo di dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Ricerca locale full-text, PDF scansionati e OCR delle schermate per Windows — ~15 MB, 100% offline, a portata di scorciatoia.</strong><br>
  Cerca nomi di file (incluso pinyin cinese), PDF scansionati, documenti Office, oltre 75 formati di codice e testo nelle immagini in millisecondi, salta direttamente alla riga esatta nell'editor oppure fornisci memoria multimodale locale agli agenti IA tramite <code>dowse mcp</code>.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Scarica v1.4.0</strong></a> ·
  <a href="https://lter.space/dowse/en/">Sito web</a> ·
  <a href="https://lter.space/dowse/en/guide/">Guida utente</a> ·
  <a href="#server-mcp-per-agenti-ia">Configurazione MCP</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="Ultima versione"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="Download"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="Stelle su GitHub"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="Stato CI"></a>
  <a href="#licenza"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="Licenza"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="Piattaforma: Windows">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.89%2B%20(2024)-orange?logo=rust&logoColor=white" alt="Rust 1.89+ (edizione 2024)"></a>
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Punteggio MCP Glama"></a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="Demo live di dowse sul repository opencode: ricerca istantanea durante la digitazione, anteprima del codice TypeScript, OCR delle immagini con visualizzatore ingrandibile e impostazioni">
</p>

---

## Perché dowse (Confronto)

| Funzionalità | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows Search | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| Open source e zero telemetria | ✓ (`MIT / Apache-2.0`) | ✗ (freeware chiuso) | ✗ (chiuso; telemetria segnalata nella GUI) | ✗ (integrato nel SO) | ✓ (EPL / GPL) |
| Nomi di file, pinyin e ricerca istantanea | ✓ (incl. pinyin completo e iniziali) | ✓ (indice MFT più veloce) | ✓ | ✓ | ✓ |
| Full-text persistente sui documenti | ✓ (Tantivy BM25 su disco: PDF, Office, `.ipynb`, 75+ formati codice) | 1.4: su richiesta · 1.5α: in RAM opzionale (~1 GB consigliato) | ✓ (molti formati) | dipende da cartelle indicizzate e IFilter | ✓ (Java / C+SQLite o ES) |
| OCR offline su schermate e PDF scansionati | ✓ (`Windows.Data.Pdf` + `Windows.Media.Ocr`, 0 B di modelli extra) | ✗ (nessun OCR nativo) | build OCR separata | dipende da SO / versione | DocFetcher: ✗ · sist2: Tesseract opzionale |
| Segmentazione cinese e GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (letterale / sottostringa) | ✓ | limitato | DocFetcher: limitato · sist2: trigrammi |
| Overlay globale e salto alla riga nell'editor | ✓ (`Alt+\`` + navigazione `Page`/`Line` + salto in Cursor/VS Code) | ✓ (finestra nomi file) | ✗ (finestra standard) | ✓ (tasto `Win`) | ✗ (finestra Java / UI web) |
| Server MCP per IA + CLI integrati | ✓ (`dowse mcp`: RRF `multi_search`, `recent_files`, firewall segreti + CLI) | CLI (`es`), nessun MCP integrato | ✗ | ✗ | sist2: CLI/Web, nessun MCP |
| Protezione cloud e segreti | ✓ (salta segnaposto cloud + blocca `.env*` e chiavi private) | sicuro (solo metadati) | dipende dalla configurazione | gestito dal SO | ✗ (può idratare i file cloud) |
| Impronta su Windows | ✓ (Rust + Tauri 2, `~15 MB`) | ✓ (C/C++ minimo) | maggiore con pacchetto OCR | integrato nel SO | JVM / Linux-first (UI web o Docker) |

**Come si integra dowse con gli altri strumenti:**

- **Affianca i launcher (`Listary`, `Flow Launcher`, `Raycast for Windows`)**: I launcher eccellono nell'avvio di app, appunti e plugin, mentre `dowse` mantiene l'indice persistente su disco di testo completo, PDF scansionati e schermate, con navigazione tra le corrispondenze (`Alt+↑/↓`) e apertura diretta a `file:line` in Cursor / VS Code (`Ctrl+Shift+Enter`).
- **Più rapido e snello degli stack RAG vettoriali da 1 GB o MCP `filesystem` grezzi (`ripgrep-all`, Python/Ollama)**: `rga` scansiona i PDF su richiesta e gli stack vettoriali richiedono modelli da diversi GB e GPU/RAM. `dowse` unisce fusione parallela RRF dei sinonimi (`multi_search` in `<10 ms`), cronologia senza parole chiave (`recent_files`) e lettura mirata tramite `char_offset` in un unico binario nativo da `~15 MB`.

---

## Funzionalità

| | |
|---|---|
| 🔍 **Ricerca istantanea e pinyin sui nomi file** | Richiamo per prefisso, caratteri CJK e ranking BM25, più corrispondenza pinyin completo e iniziali per nomi file cinesi (`baoxiao`, `bxgf`, eteronimi come `yinhang` / `xingdong`) senza gonfiare l'indice del testo |
| 📄 **Documenti, notebook e 75+ formati di codice** | PDF, DOCX/XLSX/PPTX (con limiti anti-zip-bomb da 32 MB/96 MB), celle `.ipynb` (escludendo immagini base64), oltre 75 estensioni di codice/shader/config (`.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl`, ecc.) e `Dockerfile` / `Makefile` / `Justfile` senza estensione |
| 🖼️ **OCR offline per schermate e PDF scansionati** | Riconosce testo in PNG/JPG/WebP/BMP e **PDF scansionati privi di livello testo** (contratti timbrati, fatture, avvisi, fino a 25 pagine/file) in locale tramite `Windows.Data.Pdf` + `Windows.Media.Ocr` (0 B di modelli inclusi), con zoom 1%–800% e pannello OCR evidenziato |
| 🎯 **Navigazione corrispondenze e salto all'editor** | Scorri le occorrenze nel file (`1 / N` o `Alt+↑/↓`), visualizza badge esatti `Page 14` o `Line 86` con sintassi colorata e premi `Ctrl+Shift+Enter` per aprire **Cursor / VS Code** direttamente a `file:line` |
| 🪟 **Gestione multi-cartella e temi doppi** | Scelta rapida in 1 clic (`Desktop / Documents / Downloads`), gestione multi-radice nelle Impostazioni a 3 schede (`Ctrl+,`), memoria posizione e fissaggio finestra, e temi `Framed Sheet` (chiaro) / `Smoked Mica` (scuro) |
| 🛡️ **Firewall dei segreti e ricostruzioni atomiche** | Esclude `.env*` (consentendo `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate` e chiavi private (`*.pem`, `*.key`, `id_rsa`); salta i segnaposto OneDrive/iCloud/Synology; ricostruzioni generazionali sicure e migrazione `copia → verifica → commuta` |
| 🤖 **Memoria multimodale e cronologia MCP** | Server `stdio` di sola lettura con `multi_search` (RRF `k=60`), `recent_files` (`"30m"`/`"24h"`/`"7d"`), lettura ad ancora `preview` + `read_file_chunk`, 3 prompt integrati e configurazione in 1 clic nella scheda `AI / MCP` |
| 🔒 **Local-first e zero telemetria** | L'indice resta sul tuo disco; zero richieste di rete, zero telemetria e checksum SHA-256 riproducibili in `checksums.txt` |

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="Demo di dowse che cerca il codice ERR_TAX_403 dentro uno screenshot Slack tramite OCR offline e passa subito al PDF corrispondente">
  <br><sub><b>Demo OCR su screenshot + ricerca PDF</b> — Trova <code>ERR_TAX_403</code> dentro uno screenshot di errore, verifica il testo OCR evidenziato e passa al PDF</sub>
</p>

<p align="center">
  <img src="docs/screenshots/hero.png" alt="Overlay desktop di dowse con risultati in tempo reale e anteprima evidenziata">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="Anteprima OCR immagine di dowse con pulsante di ingrandimento e pannello del testo OCR evidenziato">
      <br><sub><b>Anteprima immagine e pannello OCR</b> — Visualizzatore con zoom/pan 1%–800% ed evidenziazione dei termini OCR</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Pannello Impostazioni di dowse con temi Framed Sheet e Smoked Mica, scorciatoia, avvio automatico, lingua e percorso dell'indice">
      <br><sub><b>Temi, impostazioni e migrazione</b> — Passa istantaneamente tra Framed Sheet e Smoked Mica, personalizza scorciatoie, regole e cartella dell'indice</sub>
    </td>
  </tr>
</table>

---

## Avvio rapido

### 1. Programma di installazione Windows (Consigliato)

Scarica `dowse_*_x64-setup.exe` (`~15 MB` per `v1.4.0`, verificabile tramite `checksums.txt`) dall'[ultima release su GitHub](https://github.com/ltspace/dowse/releases/latest), eseguilo e premi `Alt+\`` per richiamare la finestra overlay.

Il programma di installazione **include inoltre il sidecar CLI `dowse` e lo aggiunge automaticamente al tuo `PATH` utente**, così `dowse` e `dowse mcp` funzionano da qualsiasi terminale subito dopo l'installazione.

> [!NOTE]
> Il programma di installazione non è firmato digitalmente, quindi Windows SmartScreen potrebbe mostrare un avviso al primo avvio. Fai clic su **Ulteriori informazioni** → **Esegui comunque** per procedere, oppure verifica lo SHA-256 rispetto al file `checksums.txt` pubblicato con ogni release.

### 2. CLI tramite Cargo (Rust 1.89+)

Installa l'ultima CLI `v1.4.0` direttamente da Git:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Nota: `crates.io` ospita attualmente `dowse` `v0.10.0`; installa da Git o da un checkout locale per le funzionalità della `v1.4.0`.)*

### 3. Riferimento rapido CLI

```powershell
dowse index D:\docs                 # indicizzazione generazionale completa sicura + OCR
dowse add E:\projects               # aggiunge un'altra radice in modo incrementale senza ricostruire tutto
dowse search 限流                    # ricerca full-text
dowse search '"精确短语"'            # ricerca frase esatta
dowse status                        # mostra percorso indice, documenti, radici e regole attive
dowse rules show                    # mostra cartelle escluse, estensioni extra, limite dimensione, skip-cloud
dowse rules set --skip-cloud true   # salta i segnaposto deidratati solo cloud (predefinito: true)
dowse watch                         # watcher in primo piano + pipeline OCR in background
dowse mcp                           # avvia il server MCP di sola lettura su stdio
```

<details>
<summary><b>Compilazione dai sorgenti (richiede Rust 1.89+ e Node.js LTS)</b></summary>

L'app desktop Tauri integra la CLI `dowse` come sidecar esterno (`crates/dowse-app/src-tauri/binaries/dowse-x86_64-pc-windows-msvc.exe`), quindi compila e copia il binario CLI prima di eseguire `npx tauri build`:

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# 1. Compila il sidecar CLI e posizionalo dove Tauri si aspetta externalBin
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe

# 2. Compila l'installer dell'overlay Tauri 2 + Svelte 5
cd crates\dowse-app
npm install
npx tauri build
```

L'installer NSIS viene generato in `target\release\bundle\nsis\`.

</details>

---

## Sintassi di ricerca

Lo stesso motore di query alimenta l'overlay desktop, la CLI e il server MCP:

| Sintassi | Comportamento | Esempio |
|---|---|---|
| Spazio, `,` o `，` | AND multi-termine (le virgole tra virgolette restano letterali) | `budget trimestrale`, `"cane", "gatto"` |
| `"..."` | Corrispondenza esatta di frase | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Cerca solo nel corpo e nel testo OCR (esclude corrispondenze solo sul nome file) | `text:deadline`, `content:"dark mode"` |
| `path:` | Corrispondenza tokenizzata nel percorso (nome file o cartelle padre) | `path:report`, `path:"miei doc"` |
| `mtime:` | Filtro per data di modifica (`>`, `>=`, `<`, `<=`; `YYYY-MM-DD` o `YYYY-MM` UTC) | `mtime:>2026-01-01`, `mtime:<=2026-07` |
| `size:` | Filtro per dimensione file (`>`, `>=`, `<`, `<=`; `b`, `kb`, `mb`, `gb`) | `size:>10mb`, `size:<500kb` |
| `OR` / `-termine` / `NOT` | Disgiunzione `OR` maiuscola; `-termine` o `NOT termine` maiuscolo per escludere | `path:a foo OR path:b bar`, `proposta -bozza` |
| `ext:` | Filtra per una singola estensione file | `rilascio ext:md` |

## Scorciatoie dell'overlay

La finestra ricorda le dimensioni personalizzate (adattate in sicurezza al monitor attivo), il rapporto del divisore ridimensionabile e le ultime 10 ricerche locali (visibili a casella vuota). I risultati sono paginati in blocchi da 50 (`‹ 1 / N ›`) e il clic destro apre un menu contestuale in stile Esplora file.

| Scorciatoia | Azione |
|---|---|
| `Alt+\`` | Mostra / nasconde l'overlay (personalizzabile nelle Impostazioni) |
| `F11` (o pulsante ingrandisci / doppio clic sulla barra del titolo) | Ingrandisce o ripristina la finestra |
| `↑` / `↓` | Seleziona risultato (attraversa i confini di pagina da 50 elementi in cima/fondo) |
| `Alt+↑` / `Alt+↓` | Scorre le occorrenze multiple (`1 / N`) all'interno del file attivo |
| `Enter` | Apre il file (o riutilizza la ricerca recente evidenziata) |
| `Ctrl+Shift+Enter` (o clic sul badge `Line N`) | Apre **Cursor** o **VS Code** direttamente a `file:line` |
| `Ctrl+Enter` | Mostra il file in Esplora file |
| `Ctrl+C` | Copia il percorso completo del file |
| `Delete` | Rimuove la voce selezionata dalle Ricerche recenti |
| `Ctrl+P` / `Ctrl+S` | Cicla il filtro tipo (`Tutti` / `Documenti` / `Codice` / `Immagini`) / Ordinamento |
| `Ctrl+D` | Fissa o sblocca la finestra in primo piano |
| `Ctrl+,` / `Ctrl+/` | Apre Impostazioni a 3 schede (`Generale` / `Indice e regole` / `AI / MCP`) / Riepilogo scorciatoie |
| `Esc` | Chiude visualizzatore zoom / finestra modale / menu, o nasconde l'overlay |

---

## Server MCP per agenti IA

`dowse mcp` avvia un server [Model Context Protocol](https://modelcontextprotocol.io) **rigorosamente di sola lettura** su `stdio`, offrendo agli agenti di programmazione memoria multimodale locale e cronologia del lavoro recente senza modelli vettoriali da 1 GB né accesso indiscriminato al filesystem. Include configurazione in 1 clic dalle Impostazioni (`AI / MCP`) per **Claude Code, Cursor, Claude Desktop e Codex** e 3 prompt pronti all'uso (`inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`).

**Claude Code e Codex (un comando):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

**Claude Desktop / Cursor / client MCP generico (`mcpServers` JSON):**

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

| Strumento | Scopo | Capacità principali |
|---|---|---|
| `multi_search` | Fusione parallela sinonimi RRF | Esegue 3–8 varianti bilingui/sinonime in `<10 ms` e fonde i ranking con `RRF (k=60)` senza modelli di embedding |
| `recent_files` | Cronologia senza parole chiave | File modificati in `"30m"`, `"24h"` o `"7d"` (filtrabili per `kind="image"`, `ext` o `path_prefix`) con estratti OCR/testo inline |
| `search` | Ricerca lessicale BM25 deterministica | `query`, `path_prefix` (confine esatto cartella), `ext` multipli, `sort` (`relevance` / `mtime` / `size`), `limit` / `offset`, `total_hits` |
| `preview` | Finestre con ancore esatte | Estratti evidenziati con `«»` accompagnati da `page`, `line` e `char_offset` Unicode esatti |
| `read_file_chunk` | Lettura mirata dallo snapshot | `offset_chars` + `max_chars` (`1..=8000`) per saltare subito alla pagina desiderata risparmiando ~90% di token di contesto |
| `index_status` | Diagnostica indice e firewall | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, regole di esclusione e blocco segreti |

---

## Formati supportati e limiti noti

- **Testo semplice, configurazione, shader e codice sorgente (75+ estensioni integrate + file senza estensione + `extra_text_exts`)**: 78 estensioni integrate (tra cui `.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl`) più file di sviluppo senza estensione (`Dockerfile`, `Makefile`, `Justfile`, ecc.). Rilevamento automatico della codifica con `chardetng` (UTF-8 con BOM e documenti cinesi **GBK** legacy).
- **Documenti e notebook**:
  - **PDF (`.pdf`)** — Estrae il testo per pagina tramite `pdf-extract` conservando i numeri `Page N`; i **PDF scansionati composti da sole immagini** (contratti timbrati, fatture, fino a **25 pagine/file**) vengono elaborati automaticamente in background con `Windows.Data.Pdf` + `Windows.Media.Ocr` (0 B di modelli extra).
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — Estrazione XML in streaming con limiti di memoria anti-zip-bomb (32 MB per voce / 96 MB per archivio; i binari legacy `.doc` / `.xls` / `.ppt` e i file cifrati non sono supportati).
  - **Jupyter Notebooks (`.ipynb`)** — Estrae le celle `code` e `markdown` ignorando il rumore delle immagini base64 negli output.
- **Immagini (OCR offline)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp` fino a `20 MB` tramite `Windows.Media.Ocr`.
- **Protezioni predefinite e firewall dei segreti**: Salta `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, cartelle nascoste `.`, file oltre `20 MB` e segnaposto solo cloud (OneDrive / iCloud / Synology Drive), bloccando inoltre `.env*` (consentendo `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate` e chiavi private (`*.pem`, `*.key`, `id_rsa`).

---

## Prestazioni e impronta

| Metrica | Risultato misurato | Ambito |
|---|---|---|
| **Installer Windows (`v1.4.0`)** | **~15 MB** (`14.66 MiB` misurato in `v1.3.0`, `0 B` di modelli extra) | `dowse_*_x64-setup.exe` (include app desktop + sidecar CLI/MCP) |
| **Latenza interattiva e MCP** | **`<15 ms` lessicale · `<10 ms` fusione RRF** | Snapshot Tantivy locale a caldo e `multi_search` (`RRF, k=60`) |
| **Indicizzazione testo (10.000 file / 437.7 MB)** | **10.0–10.6 s** | Baseline CLI verificata (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **Indicizzazione testo + OCR (15.100 file, incl. 5.100 immagini)** | **~46.6 s** (passaggio singolo) | Tutte le 5.100 immagini elaborate con OCR inline; nessun secondo passaggio pendente |
| **Working set di picco durante l'indicizzazione completa** | **~327 MB** | Misurato durante l'indicizzazione completa del corpus da 15.100 documenti |

*(Nota metodologica: i benchmark sul corpus provengono da un test CLI riproducibile su `dowse v0.7.0` con Intel Core i7-13700K / 64 GB RAM, precedente allo schema `v6`, alle ricostruzioni generazionali atomiche e agli stream OCR WinRT in memoria della `v1.3.0`.)*

---

## Privacy

L'indice e le impostazioni restano rigorosamente sulla tua macchina (`%LOCALAPPDATA%\dowse\data` per impostazione predefinita, oppure qualsiasi cartella locale scelta nelle Impostazioni). Zero richieste di rete, zero telemetria — verificabile in Monitoraggio risorse o in qualsiasi firewall. Ogni release include `checksums.txt` (SHA-256) per verificare il download. Consulta [PRIVACY.md](PRIVACY.md) per i dettagli completi.

## Stack tecnologico

Rust (edizione 2024) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba & pinyin · chardetng · Tauri 2 · Svelte 5 · `Windows.Data.Pdf` & `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## Licenza

Contributi, segnalazioni di bug e idee sono benvenuti — consulta [CONTRIBUTING.md](CONTRIBUTING.md).

Doppia licenza [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE), a tua scelta.

---

<p align="center">
  Se dowse ti aiuta a trovare più rapidamente ciò che conta, valuta di lasciargli una ⭐ su GitHub o di <a href="https://github.com/ltspace/dowse/issues">inviare un feedback</a>.
</p>
