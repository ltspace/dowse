[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | Italiano

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logo di dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Ricerca locale full-text e OCR delle schermate per Windows — ~15 MiB, 100% offline, a portata di scorciatoia.</strong><br>
  Cerca nomi di file, documenti PDF/Office, codice sorgente e testo nelle immagini in millisecondi, oppure esponi l'indice locale agli agenti IA tramite un server MCP di sola lettura.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Scarica v1.3.0</strong></a> ·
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
| Nomi di file e ricerca istantanea | ✓ | ✓ (indice MFT più veloce) | ✓ | ✓ | ✓ |
| Full-text persistente sui documenti | ✓ (Tantivy BM25 su disco) | 1.4: su richiesta · 1.5α: in RAM opzionale (~1 GB consigliato) | ✓ (molti formati) | dipende da cartelle indicizzate e IFilter | ✓ (Java / C+SQLite o ES) |
| OCR offline di schermate / immagini | ✓ (`Windows.Media.Ocr` integrato, nessun pacchetto extra) | ✗ (nessun OCR nativo) | build OCR separata | dipende da SO / versione | DocFetcher: ✗ · sist2: Tesseract opzionale |
| Segmentazione cinese e GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (letterale / sottostringa) | ✓ | limitato | DocFetcher: limitato · sist2: trigrammi |
| Overlay con scorciatoia globale | ✓ (`Alt+\`` + visualizzatore zoom/OCR) | ✓ | ✗ (finestra standard) | ✓ (tasto `Win`) | ✗ (finestra Java / UI web) |
| Server MCP per IA + CLI integrati | ✓ (`dowse mcp` + CLI nel `PATH`) | CLI (`es`), nessun MCP integrato | ✗ | ✗ | sist2: CLI/Web, nessun MCP |
| Protezione segnaposto cloud | ✓ (salta per default segnaposto OneDrive/iCloud) | sicuro (solo metadati) | dipende dalla configurazione | gestito dal SO | ✗ (può idratare i file cloud) |
| Impronta su Windows | ✓ (Rust + Tauri 2, `14.66 MiB`) | ✓ (C/C++ minimo) | maggiore con pacchetto OCR | integrato nel SO | JVM / Linux-first (UI web o Docker) |

**Come si integra dowse con gli altri strumenti:**

- **Affianca i launcher (`Listary`, `Flow Launcher`, `Raycast for Windows`)**: I launcher eccellono nell'avvio di app, cronologia appunti e plugin, ma si affidano a nomi di file, Windows Search o OCR manuale su selezione invece di mantenere un indice persistente su disco di testo completo e immagini.
- **Più leggero e deterministico degli stack RAG / solo-MCP locali (`ripgrep-all`, MCP Python/vettoriali)**: `rga` scansiona i PDF su richiesta senza indice persistente, mentre gli stack vettoriali/RAG richiedono modelli da diversi GB e runtime Python/Ollama. `dowse` mette a disposizione sia degli utenti (`Alt+\``) sia degli agenti IA (`dowse mcp`) un unico indice nativo da `14.66 MiB`.

---

## Funzionalità

| | |
|---|---|
| 🔍 **Ricerca istantanea e typeahead** | Richiamo per prefisso e caratteri CJK con ranking di rilevanza BM25 in tempo reale mentre digiti |
| 📄 **Full-text su documenti e codice** | Testo semplice, Markdown, 37 formati di testo/codice integrati (più estensioni personalizzate), PDF, DOCX, XLSX e PPTX |
| 🖼️ **OCR offline e visualizzatore con zoom** | Estrae testo da immagini PNG/JPG/WebP/BMP in locale tramite `Windows.Media.Ocr`; anteprima integrata con zoom/pan 1%–800% e pannello OCR evidenziato |
| 🈶 **Segmentazione cinese e rilevamento GBK** | Segmentazione `jieba` + BM25 (non trigrammi) e rilevamento automatico della codifica con `chardetng` per file GBK legacy |
| ⚡ **Indicizzazione incrementale e sicura per il cloud** | Monitoraggio file in tempo reale + riconciliazione `mtime`/dimensione all'avvio; percorso rapido NTFS MFT/USN (amministratore); salta per impostazione predefinita i segnaposto solo cloud di OneDrive / iCloud / Synology Drive |
| 🛡️ **Ricostruzioni atomiche e migrazione archivio** | Le ricostruzioni complete scrivono e validano in una generazione isolata prima di commutare i puntatori atomicamente; migra la cartella dell'indice dalle Impostazioni (`copia → verifica → commuta`) con sincronizzazione automatica tra Desktop, CLI e MCP |
| 🤖 **Server MCP di sola lettura** | Espone `search`, `preview`, `read_file_chunk` e `index_status` su `stdio` agli agenti IA senza contesa in scrittura |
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

Scarica `dowse_*_x64-setup.exe` (`14.66 MiB` per `v1.3.0`, verificabile tramite `checksums.txt`) dall'[ultima release su GitHub](https://github.com/ltspace/dowse/releases/latest), eseguilo e premi `Alt+\`` per richiamare la finestra overlay.

Il programma di installazione **include inoltre il sidecar CLI `dowse` e lo aggiunge automaticamente al tuo `PATH` utente**, così `dowse` e `dowse mcp` funzionano da qualsiasi terminale subito dopo l'installazione.

> [!NOTE]
> Il programma di installazione non è firmato digitalmente, quindi Windows SmartScreen potrebbe mostrare un avviso al primo avvio. Fai clic su **Ulteriori informazioni** → **Esegui comunque** per procedere, oppure verifica lo SHA-256 rispetto al file `checksums.txt` pubblicato con ogni release.

### 2. CLI tramite Cargo (Rust 1.89+)

Installa l'ultima CLI `v1.3.0` direttamente da Git:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Nota: `crates.io` ospita attualmente `dowse` `v0.10.0`; installa da Git o da un checkout locale per le funzionalità della `v1.3.0`.)*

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
| `Enter` | Apre il file (o riutilizza la ricerca recente evidenziata) |
| `Ctrl+Enter` | Mostra il file in Esplora file |
| `Ctrl+C` | Copia il percorso completo del file |
| `Delete` | Rimuove la voce selezionata dalle Ricerche recenti |
| `Ctrl+P` / `Ctrl+S` | Cicla il filtro tipo (`Tutti` / `Documenti` / `Codice` / `Immagini`) / Ordinamento |
| `Ctrl+D` | Fissa o sblocca la finestra per la sessione corrente |
| `Ctrl+,` / `Ctrl+/` | Apre Impostazioni (Generale e Regole indice) / Riepilogo scorciatoie |
| `Esc` | Chiude visualizzatore zoom / finestra modale / menu, o nasconde l'overlay |

---

## Server MCP per agenti IA

`dowse mcp` avvia un server [Model Context Protocol](https://modelcontextprotocol.io) **rigorosamente di sola lettura** su `stdio`. Ogni chiamata ricarica il lettore sulla generazione attiva e risolve dinamicamente la `storage_dir` configurata (`config.json` o `DOWSE_INDEX_DIR`), funzionando in sicurezza accanto all'app desktop o a `dowse watch` senza alcuna contesa in scrittura.

**Claude Code (un comando):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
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
| `search` | Cerca nell'indice locale | `query`, `limit` (`1..=100`), `offset` (`<= 10000`), `ext` separato da virgole, `sort` (`relevance` / `mtime` / `size`), `total_hits` |
| `preview` | Estratto contestuale e metadati | Estratto evidenziato con `«»` di ~1.500 caratteri, dimensione in byte, `mtime_unix_ms`, `kind` |
| `read_file_chunk` | Lettura paginata dallo snapshot | `offset_chars` + `max_chars` (`1..=8000`) letti esclusivamente dallo snapshot indicizzato — non apre mai percorsi arbitrari su disco |
| `index_status` | Diagnostica dell'indice | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, regole attive |

---

## Formati supportati e limiti noti

- **Testo semplice e codice sorgente (37 estensioni integrate + `extra_text_exts` personalizzate)**: `txt`, `md`, `markdown`, `log`, `csv`, `tsv`, `json`, `toml`, `yaml`, `yml`, `ini`, `cfg`, `conf`, `xml`, `html`, `htm`, `sql`, `sh`, `ps1`, `bat`, `rs`, `py`, `go`, `java`, `js`, `ts`, `jsx`, `tsx`, `c`, `h`, `cpp`, `hpp`, `cs`, `rb`, `php`, `lua`, `vue`. Le codifiche vengono rilevate automaticamente con `chardetng` (gestendo in modo pulito UTF-8 con BOM e documenti cinesi **GBK** legacy).
- **Documenti**:
  - **PDF (`.pdf`)** — Estrae esclusivamente i livelli di testo incorporati tramite `pdf-extract` *(i PDF scansionati composti da sole immagini non vengono sottoposti a OCR pagina per pagina)*.
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — Estrazione XML in streaming *(i formati binari legacy `.doc` / `.xls` / `.ppt` e i file cifrati o protetti da password non sono supportati)*.
- **Immagini (OCR offline)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp` fino a `20 MB` per file tramite `Windows.Media.Ocr` (`TryCreateFromUserProfileLanguages`).
- **Protezioni predefinite**: Salta automaticamente `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, cartelle nascoste con prefisso `.`, file oltre `20 MB` (configurabile) e segnaposto deidratati solo cloud (OneDrive / iCloud / Synology Drive).

---

## Prestazioni e impronta

| Metrica | Risultato misurato | Ambito |
|---|---|---|
| **Installer Windows (`v1.3.0`)** | **14.66 MiB** (`15,374,023` byte) | `dowse_1.3.0_x64-setup.exe` pubblicato (include app desktop + sidecar CLI/MCP) |
| **Indicizzazione testo (10.000 file / 437.7 MB)** | **10.0–10.6 s** | Baseline CLI verificata (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **Indicizzazione testo + OCR (15.100 file, incl. 5.100 immagini)** | **~46.6 s** (passaggio singolo) | Tutte le 5.100 immagini elaborate con OCR inline; nessun secondo passaggio pendente |
| **Latenza delle query (indice da 15.100 doc)** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | Su query a parola singola, frasi CJK/inglese, AND multi-parola, `ext:` e zero risultati |
| **Working set di picco durante l'indicizzazione completa** | **~327 MB** | Misurato durante l'indicizzazione completa del corpus da 15.100 documenti |

*(Nota metodologica: i benchmark sul corpus provengono da un test CLI riproducibile su `dowse v0.7.0` con Intel Core i7-13700K / 64 GB RAM, precedente allo schema `v6`, alle ricostruzioni generazionali atomiche e agli stream OCR WinRT in memoria della `v1.3.0`.)*

---

## Privacy

L'indice e le impostazioni restano rigorosamente sulla tua macchina (`%LOCALAPPDATA%\dowse\data` per impostazione predefinita, oppure qualsiasi cartella locale scelta nelle Impostazioni). Zero richieste di rete, zero telemetria — verificabile in Monitoraggio risorse o in qualsiasi firewall. Ogni release include `checksums.txt` (SHA-256) per verificare il download. Consulta [PRIVACY.md](PRIVACY.md) per i dettagli completi.

## Stack tecnologico

Rust (edizione 2024) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba · chardetng · Tauri 2 · Svelte 5 · `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## Licenza

Contributi, segnalazioni di bug e idee sono benvenuti — consulta [CONTRIBUTING.md](CONTRIBUTING.md).

Doppia licenza [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE), a tua scelta.

---

<p align="center">
  Se dowse ti aiuta a trovare più rapidamente ciò che conta, valuta di lasciargli una ⭐ su GitHub o di <a href="https://github.com/ltspace/dowse/issues">inviare un feedback</a>.
</p>
