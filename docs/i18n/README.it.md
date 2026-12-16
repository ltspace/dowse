[English](../../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | Italiano

<p align="center">
  <img src="../../crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logo di dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Cerca dentro PDF, contratti scansionati, codice e schermate alla velocità di un nome file — ~15 MB, 100% offline, per te e i tuoi agenti IA.</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Scarica v1.4.0 (~15 MB)</strong></a> ·
  <a href="https://lter.space/dowse/en/">Sito web</a> ·
  <a href="https://lter.space/dowse/en/guide/">Guida utente</a> ·
  <a href="#avvio-rapido-in-30-secondi">Configurazione MCP</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="Ultima release"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="Download"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="Stelle GitHub"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="Stato CI"></a>
  <a href="#privacy-e-licenza"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="Licenza"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="Piattaforma: Windows">
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Punteggio MCP Glama"></a>
</p>

<p align="center">
  <img src="../screenshots/demo.gif" alt="Demo live di Dowse: ricerca istantanea durante la digitazione, anteprima codice con sintassi colorata, visualizzatore zoom OCR e impostazioni">
</p>

---

## Avvio rapido in 30 secondi

### App Desktop (`Alt+\`` ovunque)

1. Scarica `dowse_*_x64-setup.exe` (`~15 MB`) dall'**[ultima release](https://github.com/ltspace/dowse/releases/latest)**.
2. Avvialo e premi **`Alt+\``** — seleziona **Desktop / Documents / Downloads** in un clic (o scegli qualsiasi cartella).
3. L'installer **aggiunge automaticamente la CLI `dowse` e il server `dowse mcp` al tuo `PATH` utente**.

> [!NOTE]
> L'installer non è ancora firmato digitalmente; se appare Windows SmartScreen, fai clic su **Ulteriori informazioni → Esegui comunque** (o verifica lo SHA-256 in `checksums.txt`).

### Collega il tuo agente IA in un comando (`dowse mcp`)

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

<details>
<summary><b>JSON per Cursor / Claude Desktop · Installazione con Cargo · Compilazione dai sorgenti</b></summary>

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

**Installa CLI via Cargo (Rust 1.89+):**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Nota: `crates.io` ospita attualmente `v0.10.0`; installa da Git per le funzionalità più recenti.)*

**Compila app desktop e CLI dai sorgenti (Rust 1.89+ e Node.js LTS):**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## Perché Dowse: tre cose che launcher e RAG locali non possono fare

### 1. OCR offline su schermate e PDF scansionati — in ~15 MB con `0 B` di modelli inclusi

Gli screenshot salvati come `Screenshot (42).png` e i contratti PDF scansionati senza livello testo sono invisibili ai launcher di nomi file. Dowse integra localmente `Windows.Data.Pdf` e `Windows.Media.Ocr` in background (fino a 25 pagine/file) — **zero download di modelli da gigabyte, nessuna NPU Copilot+ richiesta, zero caricamenti cloud**.

<p align="center">
  <img src="../screenshots/demo-ocr-pdf.gif" alt="Demo dowse che individua un codice di errore in uno screenshot Slack tramite OCR offline e apre il PDF corrispondente">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../screenshots/ocr-preview.png" alt="Anteprima immagine OCR con zoom 1%-800% e pannello testo OCR evidenziato">
      <br><sub><b>Visualizzatore Zoom 1%–800% &amp; Pannello OCR</b> — controlla caratteri minuscoli e copia il testo</sub>
    </td>
    <td width="50%" align="center">
      <img src="../screenshots/settings.png" alt="Pannello Impostazioni a 3 schede di Dowse">
      <br><sub><b>Impostazioni a 3 schede (<code>Ctrl+,</code>)</b> — temi live, scelta editor, multi-cartella e MCP</sub>
    </td>
  </tr>
</table>

### 2. Full-text con `Alt+\`` in `<15 ms`, dritto alla riga del tuo editor

Cerca nomi file in pinyin cinese (`baoxiao`, `bxgf`), testo CJK, codifica GBK o simboli di codice. Scorri le occorrenze nei file lunghi (`Alt+↑/↓`) con badge esatti `Page N` / `Line N` e premi **`Ctrl+Shift+Enter`** per aprire `file:line` direttamente nel **tuo editor preferito**: VS Code, Antigravity IDE, Cursor, Windsurf, Trae, Zed, Sublime Text, Notepad++, IDE JetBrains o un eseguibile personalizzato.

Rispetta **`.gitignore` / `.dowseignore`**, limita i file di testo/log enormi ai **primi 32 KB**, salta i segnaposto cloud (OneDrive / iCloud / Synology) e offre **4 preset JSON condivisibili** oltre alla simulazione `dowse inspect`.

<p align="center">
  <img src="../screenshots/hero.png" alt="Overlay desktop di dowse con risultati in tempo reale, anteprima evidenziata e badge di salto alla riga">
</p>

### 3. Memoria multimodale locale per agenti IA — zero modelli da 1 GB, zero fughe di segreti

Smetti di sprecare token con `grep` alla cieca o pesanti stack vettoriali. Con `dowse mcp`, il tuo assistente risponde subito a richieste come:

- *"Correggi l'errore nello screenshot che ho appena salvato."* (`recent_files` in `3,25 ms` + OCR inline)
- *"Trova la specifica PDF sul rate limiter e il codice corrispondente."* (`multi_search` RRF in `<10 ms` + ancore `first_line`/`first_page` e lettura `char_offset`)
- *"Prepara il riepilogo settimanale dai documenti modificati questa settimana."* (prompt integrato `weekly-work-digest`)

**Benchmark reale con agenti IA** *(26 repo · 9.911 documenti indicizzati · indice da 96,2 MB · mediana a caldo `dowse mcp` stdio)*:

| Attività dell'agente | Senza Dowse (PowerShell / `grep`) | Con `dowse mcp` | Impatto |
|---|---|---|---|
| **Ricerca in 1 repo** *(Rust+Node)* | `25.932 ms` (`Get-ChildItem -Recurse` filtrato; senza filtro si blocca `23,2 s` prima del 1° file) | **`5,76 ms`** *(cerca in tutti i 26 repo · `1.740 B` / ~394 tok; CLI a freddo `88,6 ms`)* | **~4.500× più veloce** |
| **Ricerca su 25–26 repo Git** | `4.789 ms` (ciclo `git grep` · `3.857 B` grezzi non ordinati · salta doc/non tracciati) | **`5,76 ms`** *(1 chiamata MCP · Top 5 BM25 + `first_line` · `1.740 B`)* | **~830× più veloce · <½ contesto** |
| **Richiamo bilingue / sinonimi** *(3x)* | `3+` turni sequenziali + deduplica manuale | **`76,13 ms`** *(1 chiamata `multi_search` RRF · `2.178 B` / ~502 tok)* | **1 chiamata vs 3+ turni** |
| **Testo in PDF compresso** | `28,1 ms` · **0 risultati** *(grep è cieco ai flussi PDF)* | **`3,48 ms`** *(`first_page: 1` + estratto · `565 B` / ~105 tok)* | **0 risultati → ancora di pagina** |
| **230 screenshot** *(261 MB)* | `14.713 ms` · **0 risultati** *(o ~200k+ token vision nel cloud)* | **`4,63 ms`** *(estratto OCR offline · `810 B` / ~138 tok · 0 upload)* | **~3.170× più veloce · -99,9% token** |

> Elimina i blocchi ricorsivi di PowerShell, taglia i token sprecati con le ancore `first_line` / `first_page` e sblocca PDF e screenshot al 100% offline.

**Rigorosamente di sola lettura e sicuro:** `read_file_chunk` legge solo gli snapshot indicizzati e il **firewall dei segreti** blocca `.env*` (eccetto `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate` e chiavi private (`*.pem`, `*.key`, `id_rsa`) durante l'indicizzazione.

---

## Confronto rapido

| Capacità | dowse | Everything | Windows Search | RAG locale / grep grezzo |
|---|---|---|---|---|
| **Open source e zero telemetria** | ✅ `MIT / Apache-2.0` | ❌ Freeware chiuso | ❌ Integrato SO | ✅ Dipende |
| **Full-text persistente sui documenti** | ✅ Tantivy BM25 (`<15 ms`) | ⚠️ 1.4 su richiesta / 1.5α RAM | ⚠️ Dipende da IFilter | ⚠️ Lento o modelli GB |
| **OCR offline (schermate e PDF)** | ✅ WinRT nativo (`0 B` extra) | ❌ Nessun OCR | ❌ Quasi assente | ❌ Richiede OCR separato |
| **Overlay e salto alla riga nell'editor** | ✅ `Alt+\`` + editor configurabile | ⚠️ Solo nomi file | ⚠️ Tasto `Win` | ❌ Solo CLI / API |
| **MCP per IA e firewall segreti** | ✅ MCP RRF 6 tool + `.env*` | ❌ Solo CLI `es` | ❌ Nessuno | ❌ Espone segreti / GPU |
| **Impronta totale** | ✅ **~15 MB** | ✅ Minima | ✅ Di sistema | ❌ 1 GB+ modelli e runtime |

---

## Riferimento rapido (espandi al bisogno)

<details>
<summary><b>Scorciatoie da tastiera e sintassi di ricerca</b></summary>

| Scorciatoia | Azione |
|---|---|
| `Alt+\`` | Mostra / nascondi overlay (personalizzabile) |
| `Ctrl+Shift+Enter` (o clic su `Line N`) | Apri a `file:line` nell'editor configurato |
| `Alt+↑` / `Alt+↓` | Scorri le occorrenze (`1 / N`) nel file attivo |
| `↑` / `↓` / `Enter` | Seleziona (attraversa pagine da 50) / Apri con app predefinita |
| `Ctrl+Enter` / `Ctrl+C` | Mostra in Esplora file / Copia percorso completo |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | Filtra tipo (`Tutti`/`Documenti`/`Codice`/`Immagini`) / Ordine / Fissa |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | Ingrandisci / Impostazioni / Riepilogo scorciatoie / Chiudi o nascondi |

**Sintassi condivisa (UI, CLI e MCP):**

| Sintassi | Significato | Esempio |
|---|---|---|
| Spazio, `,`, `，` | AND multi-termine (virgole tra virgolette letterali) | `budget trimestrale`, `"a", "b"` |
| `"..."` | Frase esatta | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Solo testo del corpo e OCR | `text:deadline`, `content:"dark mode"` |
| `path:` / `ext:` | Filtra percorso / estensione | `path:report ext:md` |
| `mtime:` / `size:` | Data modifica e dimensione (`b`/`kb`/`mb`/`gb`) | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-termine` / `NOT` | Disgiunzione `OR` maiuscola / esclusione | `a OR b`, `proposta -bozza` |
| Pinyin cinese | Nomi cinesi per pinyin completo o iniziali | `bxgf`, `baoxiao`, `yinhang` |

</details>

<details>
<summary><b>Riferimento CLI, preset e formati supportati</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # stima a secco prima di indicizzare
dowse add E:\projects --gitignore true --ocr false  # aggiunge una radice con regole dedicate
dowse index D:\docs                                 # ricostruzione generazionale sicura + OCR
dowse roots list                                    # ispeziona/modifica .gitignore e OCR per radice
dowse rules preset list                             # code-workspace / docs-archive / hybrid / minimal-clean
dowse rules preset apply code-workspace             # applica preset o esporta/importa JSON
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse search 'text:限流 ext:md,rs'                   # cerca da terminale
dowse status                                        # percorso indice, documenti, radici e regole
dowse watch                                         # watcher in primo piano + coda OCR
dowse mcp                                           # server MCP di sola lettura su stdio
```

- **Formati**: PDF (testo + OCR offline fino a 25 pagine per scansionati), Office Open XML (`docx`/`xlsx`/`pptx` con limiti anti-zip-bomb 32 MB/96 MB), celle `.ipynb` (senza rumore base64), 78 estensioni codice/shader/config, file senza estensione (`Dockerfile`/`Makefile`/`Justfile`), rilevamento UTF-8 BOM e **GBK** (`chardetng`), OCR offline per PNG/JPG/WebP/BMP.
- **Protezioni**: esclude `.git`, `node_modules`, `target`, `.venv`, `__pycache__`, regole `.gitignore`/`.dowseignore`, `exclude_exts`, testa da 32 KB per testo oltre soglia, segnaposto cloud e `.env*`/chiavi private.

</details>

<details>
<summary><b>Strumenti MCP e benchmark</b></summary>

| Strumento | Scopo | Capacità |
|---|---|---|
| `multi_search` | Fusione parallela RRF | 1–10 varianti in `<10 ms` (`k=60`), `exclude_ext`/`exclude_path`, `first_line`/`first_page` |
| `recent_files` | Cronologia | Modificati in `"30m"`/`"24h"`/`"7d"`, `kind="image"`/`"text"`, estratti OCR/testo |
| `search` | BM25 deterministico | Sintassi completa + `path_prefix`, `exclude_path`, `ext`/`exclude_ext`, `first_line`/`first_page` |
| `preview` | Contesto con ancore | Finestre evidenziate `«»` con `page`, `line` e `char_offset` esatti |
| `read_file_chunk` | Lettura snapshot | `offset_chars` + `max_chars` (`1..=8000`) solo dall'indice |
| `index_status` | Diagnostica | Numero documenti, `roots`, spazio disco e regole attive |

Prompt integrati (`Ctrl+,` → `AI / MCP`): `inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`.

| Metrica | Risultato | Note |
|---|---|---|
| **Installer Windows (`v1.4.0`)** | **~15 MB** (`0 B` modelli) | Installer NSIS (app + sidecar CLI/MCP) |
| **Latenza a caldo** | **`<15 ms` ricerca · `<10 ms` RRF** | Snapshot Tantivy locale (`k=60`) |
| **Indicizzazione testo CLI (10k / 437.7 MB)** | **10.0–10.6 s** | Baseline `v0.7.0` (i7-13700K / 64 GB RAM) |
| **CLI testo + OCR (15.1k, 5.1k PNG)** | **~46.6 s** (picco **~327 MB** RAM) | Passaggio singolo pre-schema `v6` |

</details>

---

## Privacy e licenza

L'indice e le impostazioni restano esclusivamente sul tuo computer (`%LOCALAPPDATA%\dowse\data`, spostabile dalle Impostazioni), con zero rete e zero telemetria. Vedi [PRIVACY.md](../PRIVACY.md).

Contributi benvenuti in [CONTRIBUTING.md](../../.github/CONTRIBUTING.md). Doppia licenza [MIT](../../LICENSE-MIT) o [Apache-2.0](../../LICENSE-APACHE).

---

<p align="center">
  Se dowse ti aiuta a trovare più rapidamente ciò che conta, valuta di lasciargli una ⭐ su GitHub o di <a href="https://github.com/ltspace/dowse/issues">inviare un feedback</a>.
</p>
