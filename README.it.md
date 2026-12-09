[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | Italiano

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logo di dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  Motore di ricerca locale open source per Windows. Trova nomi di file, contenuti PDF e Office, codice sorgente e testo nelle schermate con una sola scorciatoia.
</p>

<p align="center">
  <a href="https://lter.space/dowse/">Sito web</a> ·
  <a href="https://github.com/ltspace/dowse/releases/latest">Scarica l'ultima versione</a>
</p>

![Demo live di Dowse sul repository di opencode: ricerca istantanea, anteprima del codice, OCR nelle immagini con visualizzatore ingrandibile e impostazioni](docs/screenshots/demo.gif)

## Funzionalità

| | |
|---|---|
| 🔍 **Ricerca per nome** | Risultati immediati durante la digitazione |
| 📄 **Ricerca nel contenuto** | Testo, Markdown, codice, PDF, Word, Excel e PowerPoint |
| 🖼️ **OCR delle immagini** | Testo in PNG / JPG / WebP / BMP tramite Windows.Media.Ocr, completamente offline |
| 🈶 **Segmentazione del cinese** | jieba + BM25 invece dei trigrammi, con rilevamento automatico di GBK |
| ⚡ **Indicizzazione incrementale** | Monitoraggio in tempo reale, riconciliazione all'avvio e salto predefinito dei segnaposto solo cloud |
| 🤖 **Server MCP** | Espone la ricerca locale agli agenti IA tramite stdio |
| 🚀 **Percorso rapido NTFS** | MFT + USN Journal con privilegi di amministratore e fallback automatico |

Dati e indice restano sul PC (puoi spostare la cartella di archiviazione in un'altra posizione locale dalle Impostazioni). Non ci sono telemetria né traffico di rete.

## Avvio rapido

Scarica `dowse-app_*_x64-setup.exe` dall'[ultima versione](https://github.com/ltspace/dowse/releases/latest), installalo e premi `Alt+\`` per aprire la ricerca.

Il programma di installazione non è firmato. Se Windows SmartScreen mostra un avviso, scegli **Ulteriori informazioni** e poi **Esegui comunque**.

Compilazione dai sorgenti:

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# CLI
cargo run -p dowse -- index D:\docs
cargo run -p dowse -- search parola

# Interfaccia Tauri
cd crates/dowse-app
npm install
cargo tauri build
```

## Comandi dell'interfaccia

- `Alt+\``: mostra o nasconde
- `F11` (o pulsante in alto a destra / doppio clic sullo spazio libero della barra): ingrandisce o ripristina
- `↑` / `↓`: seleziona i risultati e cambia pagina ai bordi dell'elenco
- `Enter`: apre il file
- `Ctrl+Enter`: mostra il file in Esplora file
- `Ctrl+C`: copia il percorso
- `Esc`: nasconde la finestra (o chiude il visualizzatore immagini ingrandito)
- `Ctrl+P`: filtra per tipo
- `Ctrl+S`: ordina
- `Ctrl+D`: fissa la finestra quando perde il focus
- `Ctrl+/`: scorciatoie da tastiera
- `Ctrl+,`: apre le impostazioni (scorciatoia, avvio automatico, lingua, migrazione della cartella dell'indice e regole tra cui il salto dei file solo cloud)

I risultati sono suddivisi in pagine da 50 (il discreto controllo `‹ 1 / N ›` appare soltanto quando serve). La finestra supporta ridimensionamento libero con memoria delle dimensioni, divisore trascinabile tra elenco e anteprima, visualizzatore immagini ingrandibile con zoom/pan insieme al testo OCR espandibile, nonché query AND separate da virgole e operatore `text:` / `content:` limitato al contenuto.

## Server MCP

`dowse mcp` avvia su stdio un server MCP di sola lettura per l'indice locale.

```text
claude mcp add --scope user dowse -- dowse mcp
```

Fornisce quattro strumenti: `search`, `preview`, `read_file_chunk` e `index_status`. `search` supporta paginazione `limit` / `offset`, conteggio totale, filtro per estensione e ordinamento; `read_file_chunk` pagina in modo limitato il testo già presente nell'indice.

## Tecnologie

Rust · tantivy · jieba · Tauri 2 · Svelte 5 · Windows.Media.Ocr · Win32 (MFT / USN Journal)

## Licenza

Doppia licenza [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE), a scelta.
