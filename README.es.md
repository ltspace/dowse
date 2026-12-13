[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | Español | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logotipo de dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Búsqueda local de texto completo, PDF escaneados y OCR de capturas para Windows — ~15 MB, 100 % sin conexión, a un solo atajo.</strong><br>
  Encuentra nombres de archivo (incluido pinyin chino), PDF escaneados, documentos Office, más de 75 formatos de código y texto en imágenes en milisegundos, salta directo a la línea exacta en tu editor o dota de memoria multimodal local a agentes de IA mediante <code>dowse mcp</code>.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Descargar v1.4.0</strong></a> ·
  <a href="https://lter.space/dowse/en/">Sitio web</a> ·
  <a href="https://lter.space/dowse/en/guide/">Guía de usuario</a> ·
  <a href="#servidor-mcp-para-agentes-de-ia">Configuración MCP</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="Última versión"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="Descargas"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="Estrellas en GitHub"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="Estado de CI"></a>
  <a href="#licencia"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="Licencia"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="Plataforma: Windows">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.89%2B%20(2024)-orange?logo=rust&logoColor=white" alt="Rust 1.89+ (edición 2024)"></a>
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Puntuación MCP en Glama"></a>
</p>

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="Demostración en vivo de dowse buscando en el repositorio de opencode: búsqueda instantánea mientras escribes, vista previa de código TypeScript, OCR de imágenes con visor ampliable y ajustes">
</p>

---

## Por qué dowse (Comparativa)

| Capacidad | dowse | Everything (1.4 / 1.5) | AnyTXT Searcher | Windows Search | DocFetcher / sist2 |
|---|:---:|:---:|:---:|:---:|:---:|
| Código abierto y cero telemetría | ✓ (`MIT / Apache-2.0`) | ✗ (freeware cerrado) | ✗ (cerrado; analítica señalada en la GUI) | ✗ (integrado en el SO) | ✓ (EPL / GPL) |
| Nombres de archivo, pinyin y búsqueda instantánea | ✓ (incl. pinyin completo e iniciales) | ✓ (índice MFT más rápido) | ✓ | ✓ | ✓ |
| Texto completo persistente en documentos | ✓ (Tantivy BM25 en disco: PDF, Office, `.ipynb`, 75+ formatos de código) | 1.4: bajo demanda · 1.5α: en RAM opcional (~1 GB recomendado) | ✓ (amplios formatos) | depende de carpetas indexadas e IFilters | ✓ (Java / C+SQLite o ES) |
| OCR sin conexión en capturas y PDF escaneados | ✓ (`Windows.Data.Pdf` + `Windows.Media.Ocr`, 0 B de modelos extra) | ✗ (sin OCR nativo) | compilación OCR aparte | depende del SO / versión | DocFetcher: ✗ · sist2: Tesseract opcional |
| Segmentación de chino y GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (literal / subcadena) | ✓ | limitado | DocFetcher: limitado · sist2: trigramas |
| Panel flotante y salto a línea en editor | ✓ (`Alt+\`` + navegación `Page`/`Line` + salto a Cursor/VS Code) | ✓ (ventana de nombres) | ✗ (ventana estándar) | ✓ (tecla `Win`) | ✗ (ventana Java / UI web) |
| Servidor MCP para IA + CLI integrados | ✓ (`dowse mcp`: RRF `multi_search`, `recent_files`, cortafuegos de secretos + CLI) | CLI (`es`), sin MCP integrado | ✗ | ✗ | sist2: CLI/Web, sin MCP |
| Protección de nube y secretos | ✓ (omite marcadores en la nube + bloquea `.env*` y claves privadas) | seguro (solo metadatos) | depende de configuración | gestionado por el SO | ✗ (puede hidratar archivos) |
| Huella en Windows | ✓ (Rust + Tauri 2, `~15 MB`) | ✓ (C/C++ mínimo) | mayor con paquete OCR | integrado en el SO | JVM / enfoque Linux (UI web o Docker) |

**Cómo encaja dowse junto a otras herramientas:**

- **Complementa a los lanzadores (`Listary`, `Flow Launcher`, `Raycast for Windows`)**: Los lanzadores destacan en abrir aplicaciones, portapapeles y plugins, mientras que `dowse` mantiene el índice persistente de texto completo, PDF escaneados y capturas con navegación entre coincidencias (`Alt+↑/↓`) y salto directo a `file:line` en Cursor / VS Code (`Ctrl+Shift+Enter`).
- **Más rápido y ligero que pilas RAG vectoriales de 1 GB o MCPs `filesystem` sin filtro (`ripgrep-all`, Python/Ollama)**: `rga` reescanea PDFs bajo demanda y las pilas vectoriales exigen modelos de varios GB y GPU/RAM. `dowse` ofrece fusión paralela de sinónimos RRF (`multi_search` en `<10 ms`), línea temporal sin palabras clave (`recent_files`) y lectura por anclas `char_offset` en un único binario nativo de `~15 MB`.

---

## Características

| | |
|---|---|
| 🔍 **Búsqueda instantánea y pinyin en nombres** | Coincidencia de prefijos, caracteres CJK y BM25, más búsqueda por pinyin completo o iniciales (`baoxiao`, `bxgf`, heterónimos como `yinhang` / `xingdong`) sin inflar el índice del cuerpo |
| 📄 **Documentos, notebooks y 75+ formatos de código** | PDF, DOCX/XLSX/PPTX (con límites anti-zip-bomb de 32 MB/96 MB), celdas `.ipynb` (omitiendo imágenes base64), más de 75 extensiones de código/shaders/config (`.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl`, etc.) y `Dockerfile` / `Makefile` / `Justfile` sin extensión |
| 🖼️ **OCR sin conexión para capturas y PDF escaneados** | Extrae texto de PNG/JPG/WebP/BMP y **PDF escaneados sin capa de texto** (contratos sellados, facturas, avisos, hasta 25 páginas/archivo) localmente mediante `Windows.Data.Pdf` + `Windows.Media.Ocr` (0 B de modelos incluidos), con visor zoom 1 %–800 % y panel OCR resaltado |
| 🎯 **Navegador de coincidencias y salto al editor** | Recorre coincidencias dentro del archivo (`1 / N` o `Alt+↑/↓`), consulta insignias exactas `Page 14` o `Line 86` con resaltado de sintaxis y pulsa `Ctrl+Shift+Enter` para abrir **Cursor / VS Code** directamente en `file:line` |
| 🪟 **Gestión multirraíz y temas duales** | Selección rápida en 1 clic (`Desktop / Documents / Downloads`), gestor de múltiples carpetas en Ajustes de 3 pestañas (`Ctrl+,`), memoria de posición y fijado de ventana, y temas `Framed Sheet` (claro) / `Smoked Mica` (oscuro) |
| 🛡️ **Cortafuegos de secretos y reconstrucciones atómicas** | Excluye `.env*` (permitiendo `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate` y claves privadas (`*.pem`, `*.key`, `id_rsa`); omite marcadores de OneDrive/iCloud/Synology; reconstrucciones generacionales seguras y migración `copiar → verificar → cambiar` |
| 🤖 **Memoria multimodal y línea temporal MCP** | Servidor `stdio` de solo lectura con `multi_search` (RRF `k=60`), `recent_files` (`"30m"`/`"24h"`/`"7d"`), lectura por anclas `preview` + `read_file_chunk`, 3 prompts integrados y configuración en 1 clic en `AI / MCP` |
| 🔒 **Local primero y cero telemetría** | El índice permanece en tu disco; cero solicitudes de red, cero telemetría y sumas SHA-256 reproducibles en `checksums.txt` |

<p align="center">
  <img src="docs/screenshots/demo-ocr-pdf.gif" alt="Demostración de dowse buscando el código ERR_TAX_403 dentro de una captura de Slack mediante OCR sin conexión y saltando al PDF correspondiente">
  <br><sub><b>Demo de OCR en capturas + búsqueda en PDF</b> — Localiza <code>ERR_TAX_403</code> dentro de una captura de error, inspecciona el texto OCR resaltado y salta al PDF</sub>
</p>

<p align="center">
  <img src="docs/screenshots/hero.png" alt="Superposición de escritorio de dowse con resultados en tiempo real y vista previa resaltada">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/ocr-preview.png" alt="Vista previa OCR de imagen en dowse con botón para ampliar y panel de texto OCR resaltado">
      <br><sub><b>Vista previa de imagen y panel OCR</b> — Visor con zoom/paneo del 1 % al 800 % y términos OCR resaltados</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings.png" alt="Panel de Ajustes de dowse con temas Framed Sheet y Smoked Mica, atajo, inicio automático, idioma y ubicación del índice">
      <br><sub><b>Temas, ajustes y migración</b> — Cambia en vivo entre Framed Sheet y Smoked Mica, personaliza atajos, reglas y ruta del índice</sub>
    </td>
  </tr>
</table>

---

## Inicio rápido

### 1. Instalador de Windows (Recomendado)

Descarga `dowse_*_x64-setup.exe` (`~15 MB` en `v1.4.0`, verificable con `checksums.txt`) desde la [última versión en GitHub](https://github.com/ltspace/dowse/releases/latest), ejecútalo y pulsa `Alt+\`` para abrir el panel flotante.

El instalador también **incluye el binario CLI `dowse` y lo añade automáticamente a tu `PATH` de usuario**, por lo que `dowse` y `dowse mcp` funcionan desde cualquier terminal nada más instalarlo.

> [!NOTE]
> El instalador no está firmado digitalmente, por lo que Windows SmartScreen puede mostrar una advertencia en el primer inicio. Haz clic en **Más información** → **Ejecutar de todas formas** para continuar, o verifica el SHA-256 del archivo con el `checksums.txt` publicado en cada lanzamiento.

### 2. CLI mediante Cargo (Rust 1.89+)

Instala la última CLI `v1.4.0` directamente desde Git:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Nota: `crates.io` aloja actualmente `dowse` `v0.10.0`; instala desde Git o desde una copia local para disponer de las novedades de `v1.4.0`.)*

### 3. Referencia rápida de CLI

```powershell
dowse index D:\docs                 # indexación generacional completa segura + OCR
dowse add E:\projects               # añade otra raíz de forma incremental sin reconstruir todo
dowse search 限流                    # búsqueda de texto completo
dowse search '"精确短语"'            # búsqueda por frase exacta
dowse status                        # muestra ruta del índice, documentos, raíces y reglas activas
dowse rules show                    # consulta carpetas excluidas, extensiones extra, límite y skip-cloud
dowse rules set --skip-cloud true   # omite marcadores deshidratados solo en la nube (por defecto: true)
dowse watch                         # vigilante en primer plano + cola OCR en segundo plano
dowse mcp                           # inicia el servidor MCP de solo lectura por stdio
```

<details>
<summary><b>Compilar desde el código fuente (requiere Rust 1.89+ y Node.js LTS)</b></summary>

La aplicación de escritorio Tauri empaqueta la CLI `dowse` como *sidecar* externo (`crates/dowse-app/src-tauri/binaries/dowse-x86_64-pc-windows-msvc.exe`), por lo que debes compilar y copiar el binario CLI antes de ejecutar `npx tauri build`:

```powershell
git clone https://github.com/ltspace/dowse && cd dowse

# 1. Compilar el sidecar CLI y colocarlo donde Tauri espera externalBin
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe

# 2. Compilar el instalador de la interfaz Tauri 2 + Svelte 5
cd crates\dowse-app
npm install
npx tauri build
```

El instalador NSIS se genera en `target\release\bundle\nsis\`.

</details>

---

## Sintaxis de búsqueda

El mismo motor de consultas alimenta el panel de escritorio, la CLI y el servidor MCP:

| Sintaxis | Comportamiento | Ejemplo |
|---|---|---|
| Espacio, `,` o `，` | AND entre múltiples términos (las comas dentro de comillas son literales) | `presupuesto trimestral`, `"perro", "gato"` |
| `"..."` | Coincidencia exacta de frase | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Busca solo en cuerpo y texto OCR (excluye coincidencias solo en nombre de archivo) | `text:deadline`, `content:"dark mode"` |
| `path:` | Coincidencia tokenizada en ruta (nombre de archivo o carpetas padre) | `path:informes`, `path:"mis docs"` |
| `mtime:` | Filtro por fecha de modificación (`>`, `>=`, `<`, `<=`; `YYYY-MM-DD` o `YYYY-MM` UTC) | `mtime:>2026-01-01`, `mtime:<=2026-07` |
| `size:` | Filtro por tamaño de archivo (`>`, `>=`, `<`, `<=`; `b`, `kb`, `mb`, `gb`) | `size:>10mb`, `size:<500kb` |
| `OR` / `-término` / `NOT` | Disyunción `OR` en mayúsculas; `-término` o `NOT término` en mayúsculas para excluir | `path:a foo OR path:b bar`, `propuesta -borrador` |
| `ext:` | Filtra por una extensión de archivo concreta | `despliegue ext:md` |

## Atajos de la ventana flotante

La ventana recuerda su tamaño personalizado (ajustado de forma segura al monitor activo), la proporción del panel divisible y las últimas 10 búsquedas locales (visibles cuando la barra está vacía). Los resultados se paginan de 50 en 50 (`‹ 1 / N ›`) y el clic derecho abre un menú contextual estilo Explorador.

| Atajo | Acción |
|---|---|
| `Alt+\`` | Mostrar u ocultar la ventana flotante (reconfigurable en Ajustes) |
| `F11` (o botón maximizar / doble clic en la barra de título) | Maximizar o restaurar la ventana |
| `↑` / `↓` | Seleccionar resultado (cruza los límites de página de 50 elementos arriba/abajo) |
| `Alt+↑` / `Alt+↓` | Saltar entre múltiples coincidencias (`1 / N`) dentro del archivo actual |
| `Enter` | Abrir archivo (o reutilizar la búsqueda reciente seleccionada) |
| `Ctrl+Shift+Enter` (o clic en insignia `Line N`) | Abrir **Cursor** o **VS Code** directamente en `file:line` |
| `Ctrl+Enter` | Mostrar archivo en el Explorador |
| `Ctrl+C` | Copiar ruta completa del archivo |
| `Delete` | Eliminar la entrada seleccionada de Búsquedas recientes |
| `Ctrl+P` / `Ctrl+S` | Cambiar filtro de tipo (`Todos` / `Documentos` / `Código` / `Imágenes`) / Orden |
| `Ctrl+D` | Fijar o desfijar la ventana siempre visible |
| `Ctrl+,` / `Ctrl+/` | Abrir Ajustes de 3 pestañas (`General` / `Índice y reglas` / `AI / MCP`) / Guía rápida de atajos |
| `Esc` | Cerrar visor de imagen ampliada / diálogo / menú, u ocultar la ventana |

---

## Servidor MCP para agentes de IA

`dowse mcp` inicia un servidor [Model Context Protocol](https://modelcontextprotocol.io) **estrictamente de solo lectura** por `stdio`, proporcionando memoria multimodal local y línea temporal de trabajo reciente sin modelos vectoriales de 1 GB ni acceso indiscriminado al disco. Incluye configuración en 1 clic desde Ajustes (`AI / MCP`) para **Claude Code, Cursor, Claude Desktop y Codex**, más 3 prompts integrados (`inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`).

**Claude Code y Codex (un comando):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

**Claude Desktop / Cursor / cliente MCP genérico (JSON `mcpServers`):**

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

| Herramienta | Propósito | Capacidades principales |
|---|---|---|
| `multi_search` | Fusión paralela de sinónimos RRF | Ejecuta 3–8 variantes bilingües/sinónimas en `<10 ms` y fusiona con `RRF (k=60)` sin modelos de embeddings |
| `recent_files` | Línea temporal sin palabras clave | Archivos modificados en `"30m"`, `"24h"` o `"7d"` (filtrables por `kind="image"`, `ext` o `path_prefix`) con extractos OCR/texto en línea |
| `search` | Búsqueda léxica BM25 determinista | `query`, `path_prefix` (límite exacto de carpeta), múltiples `ext`, `sort` (`relevance` / `mtime` / `size`), `limit` / `offset`, `total_hits` |
| `preview` | Ventanas con anclas exactas | Fragmentos resaltados con `«»` acompañados de `page`, `line` y `char_offset` Unicode exactos |
| `read_file_chunk` | Lectura por salto de ancla | `offset_chars` + `max_chars` (`1..=8000`) para saltar directo a la página deseada ahorrando ~90 % de tokens de contexto |
| `index_status` | Diagnóstico de índice y cortafuegos | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, reglas de exclusión y bloqueo de secretos |

---

## Formatos compatibles y consideraciones

- **Texto plano, configuración, shaders y código fuente (75+ extensiones integradas + archivos sin extensión + `extra_text_exts`)**: 78 extensiones integradas (incluyendo `.svelte`, `.astro`, `.kt`, `.swift`, `.zig`, `.proto`, `.tf`, `.wgsl`) más archivos de desarrollo sin extensión (`Dockerfile`, `Makefile`, `Justfile`, etc.). Detección automática de codificación con `chardetng` (UTF-8 con BOM y **GBK** chino heredado).
- **Documentos y notebooks**:
  - **PDF (`.pdf`)** — Extrae texto por página mediante `pdf-extract` conservando números `Page N`; los **PDF escaneados compuestos solo por imágenes** (contratos sellados, facturas, hasta **25 páginas/archivo**) se procesan automáticamente en segundo plano con `Windows.Data.Pdf` + `Windows.Media.Ocr` (0 B de modelos extra).
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — Extracción XML en streaming con límites de memoria anti-zip-bomb (32 MB por entrada / 96 MB por archivo; no se admiten `.doc` / `.xls` / `.ppt` binarios ni archivos cifrados).
  - **Jupyter Notebooks (`.ipynb`)** — Extrae celdas `code` y `markdown` omitiendo el ruido de imágenes base64 en las salidas.
- **Imágenes (OCR sin conexión)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp` de hasta `20 MB` mediante `Windows.Media.Ocr`.
- **Protecciones predeterminadas y cortafuegos de secretos**: Omite `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, carpetas ocultas `.`, archivos mayores de `20 MB` y marcadores en la nube (OneDrive / iCloud / Synology Drive), además de bloquear `.env*` (permitiendo `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate` y claves privadas (`*.pem`, `*.key`, `id_rsa`).

---

## Rendimiento y huella

| Métrica | Resultado medido | Alcance |
|---|---|---|
| **Instalador de Windows (`v1.4.0`)** | **~15 MB** (`14.66 MiB` medido en `v1.3.0`, `0 B` de modelos extra) | `dowse_*_x64-setup.exe` (incluye app de escritorio + sidecar CLI/MCP) |
| **Latencia interactiva y MCP** | **`<15 ms` léxica · `<10 ms` fusión RRF** | Instantánea Tantivy local en caliente y `multi_search` (`RRF, k=60`) |
| **Indexación de texto (10 000 archivos / 437.7 MB)** | **10.0–10.6 s** | Línea base verificada de CLI (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **Indexación texto + OCR (15 100 archivos, incl. 5100 imágenes)** | **~46.6 s** (una sola pasada) | Las 5100 imágenes se procesaron con OCR en línea, sin segunda pasada pendiente |
| **Memoria de trabajo pico durante la indexación completa** | **~327 MB** | Medida durante la construcción completa del corpus de 15 100 documentos |

*(Nota metodológica: las cifras de corpus proceden de una prueba reproducible de CLI en `dowse v0.7.0` sobre Intel Core i7-13700K / 64 GB RAM antes del esquema `v6`, las reconstrucciones generacionales atómicas y los flujos WinRT en memoria de `v1.3.0`.)*

---

## Privacidad

Tu índice y configuración permanecen estrictamente en tu equipo (`%LOCALAPPDATA%\dowse\data` por defecto, o cualquier carpeta local elegida en Ajustes). Cero solicitudes de red y cero telemetría — verificable en el Monitor de recursos o en cualquier cortafuegos. Cada lanzamiento incluye `checksums.txt` (SHA-256) para comprobar la descarga. Consulta [PRIVACY.md](PRIVACY.md) para más detalles.

## Stack tecnológico

Rust (edición 2024) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba & pinyin · chardetng · Tauri 2 · Svelte 5 · `Windows.Data.Pdf` & `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## Licencia

Contribuciones e informes de errores bienvenidos en [CONTRIBUTING.md](CONTRIBUTING.md).

Doble licencia bajo [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE), a tu elección.

---

<p align="center">
  Si dowse te ayuda a encontrar antes lo que importa, considera darle una ⭐ en GitHub o <a href="https://github.com/ltspace/dowse/issues">compartir tu opinión</a>.
</p>
