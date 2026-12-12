[English](README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | Español | [Italiano](README.it.md)

<p align="center">
  <img src="crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logotipo de dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Búsqueda local de texto completo y OCR de capturas para Windows — ~15 MiB, 100 % sin conexión, a un solo atajo.</strong><br>
  Encuentra nombres de archivo, documentos PDF/Office, código fuente y texto en imágenes en milisegundos, o expón tu índice local a agentes de IA mediante un servidor MCP de solo lectura.
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Descargar v1.3.0</strong></a> ·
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
| Nombres de archivo y búsqueda instantánea | ✓ | ✓ (índice MFT más rápido) | ✓ | ✓ | ✓ |
| Texto completo persistente en documentos | ✓ (Tantivy BM25 en disco) | 1.4: bajo demanda · 1.5α: en RAM opcional (~1 GB recomendado) | ✓ (amplios formatos) | depende de carpetas indexadas e IFilters | ✓ (Java / C+SQLite o ES) |
| OCR de capturas / imágenes sin conexión | ✓ (`Windows.Media.Ocr` integrado, sin paquete extra) | ✗ (sin OCR nativo) | compilación OCR aparte | depende del SO / versión | DocFetcher: ✗ · sist2: Tesseract opcional |
| Segmentación de chino y GBK | ✓ (`jieba` + BM25 + `chardetng` GBK) | — (literal / subcadena) | ✓ | limitado | DocFetcher: limitado · sist2: trigramas |
| Panel con atajo global | ✓ (`Alt+\`` + visor con zoom y OCR) | ✓ | ✗ (ventana estándar) | ✓ (tecla `Win`) | ✗ (ventana Java / UI web) |
| Servidor MCP para IA + CLI integrados | ✓ (`dowse mcp` + CLI en `PATH`) | CLI (`es`), sin MCP integrado | ✗ | ✗ | sist2: CLI/Web, sin MCP |
| Protección de archivos en la nube | ✓ (omite por defecto marcadores OneDrive/iCloud) | seguro (solo metadatos) | depende de configuración | gestionado por el SO | ✗ (puede hidratar archivos) |
| Huella en Windows | ✓ (Rust + Tauri 2, `14.66 MiB`) | ✓ (C/C++ mínimo) | mayor con paquete OCR | integrado en el SO | JVM / enfoque Linux (UI web o Docker) |

**Cómo encaja dowse junto a otras herramientas:**

- **Complementa a los lanzadores (`Listary`, `Flow Launcher`, `Raycast for Windows`)**: Los lanzadores destacan en abrir aplicaciones, historial del portapapeles y plugins, pero dependen de nombres de archivo, Windows Search o OCR manual de regiones en lugar de mantener un índice persistente en disco de texto completo e imágenes.
- **Más ligero y determinista que pilas locales RAG / solo MCP (`ripgrep-all`, MCPs en Python/vectores)**: `rga` explora PDFs bajo demanda sin índice persistente, mientras que las pilas vectoriales/RAG requieren modelos de varios GB y entornos Python/Ollama. `dowse` ofrece tanto a personas (`Alt+\``) como a agentes de IA (`dowse mcp`) un único índice nativo de `14.66 MiB`.

---

## Características

| | |
|---|---|
| 🔍 **Búsqueda instantánea y por prefijo** | Coincidencia de prefijos y caracteres CJK con ordenación por relevancia BM25 en tiempo real mientras escribes |
| 📄 **Texto completo en documentos y código** | Texto plano, Markdown, 37 extensiones de texto/código integradas (más extensiones personalizadas), PDF, DOCX, XLSX y PPTX |
| 🖼️ **OCR sin conexión y visor con zoom** | Extrae texto de imágenes PNG/JPG/WebP/BMP localmente mediante `Windows.Media.Ocr`; vista previa integrada con zoom/paneo del 1 % al 800 % y panel OCR con términos resaltados |
| 🈶 **Segmentación de chino y detección GBK** | Segmentación con `jieba` + BM25 (no trigramas) y detección automática de codificación con `chardetng` para archivos GBK heredados |
| ⚡ **Indexación incremental y segura en la nube** | Vigilancia en vivo + conciliación por `mtime`/tamaño al iniciar; ruta rápida NTFS MFT/USN (administrador); omite por defecto marcadores deshidratados de OneDrive / iCloud / Synology Drive |
| 🛡️ **Reconstrucciones atómicas y migración de almacenamiento** | Las reconstrucciones completas escriben y validan en una generación aislada antes de cambiar punteros atómicamente; migra el índice desde Ajustes (`copiar → verificar → cambiar`) con sincronización automática entre Escritorio, CLI y MCP |
| 🤖 **Servidor MCP de solo lectura** | Expone `search`, `preview`, `read_file_chunk` e `index_status` por `stdio` a agentes de IA sin contención de escritura |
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

Descarga `dowse_*_x64-setup.exe` (`14.66 MiB` en `v1.3.0`, verificable con `checksums.txt`) desde la [última versión en GitHub](https://github.com/ltspace/dowse/releases/latest), ejecútalo y pulsa `Alt+\`` para abrir el panel flotante.

El instalador también **incluye el binario CLI `dowse` y lo añade automáticamente a tu `PATH` de usuario**, por lo que `dowse` y `dowse mcp` funcionan desde cualquier terminal nada más instalarlo.

> [!NOTE]
> El instalador no está firmado digitalmente, por lo que Windows SmartScreen puede mostrar una advertencia en el primer inicio. Haz clic en **Más información** → **Ejecutar de todas formas** para continuar, o verifica el SHA-256 del archivo con el `checksums.txt` publicado en cada lanzamiento.

### 2. CLI mediante Cargo (Rust 1.89+)

Instala la última CLI `v1.3.0` directamente desde Git:

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Nota: `crates.io` aloja actualmente `dowse` `v0.10.0`; instala desde Git o desde una copia local para disponer de las novedades de `v1.3.0`.)*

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
| `Enter` | Abrir archivo (o reutilizar la búsqueda reciente seleccionada) |
| `Ctrl+Enter` | Mostrar archivo en el Explorador |
| `Ctrl+C` | Copiar ruta completa del archivo |
| `Delete` | Eliminar la entrada seleccionada de Búsquedas recientes |
| `Ctrl+P` / `Ctrl+S` | Cambiar filtro de tipo (`Todos` / `Documentos` / `Código` / `Imágenes`) / Orden |
| `Ctrl+D` | Fijar o desfijar la ventana durante la sesión actual |
| `Ctrl+,` / `Ctrl+/` | Abrir Ajustes (General y Reglas del índice) / Guía rápida de atajos |
| `Esc` | Cerrar visor de imagen ampliada / diálogo / menú, u ocultar la ventana |

---

## Servidor MCP para agentes de IA

`dowse mcp` inicia un servidor [Model Context Protocol](https://modelcontextprotocol.io) **estrictamente de solo lectura** por `stdio`. Cada llamada recarga el lector sobre la generación activa y resuelve dinámicamente el `storage_dir` configurado (`config.json` o `DOWSE_INDEX_DIR`), por lo que convive sin bloqueos ni contención de escritura junto a la aplicación de escritorio o `dowse watch`.

**Claude Code (un comando):**

```powershell
claude mcp add --scope user dowse -- dowse mcp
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
| `search` | Buscar en el índice local | `query`, `limit` (`1..=100`), `offset` (`<= 10000`), `ext` separado por comas, `sort` (`relevance` / `mtime` / `size`), `total_hits` |
| `preview` | Fragmento contextual y metadatos | Extracto resaltado con `«»` de ~1500 caracteres, tamaño en bytes, `mtime_unix_ms`, `kind` |
| `read_file_chunk` | Lectura paginada desde la instantánea | `offset_chars` + `max_chars` (`1..=8000`) leídos estrictamente desde la instantánea indexada — nunca abre rutas arbitrarias del disco |
| `index_status` | Diagnóstico del índice | `num_docs`, `roots`, `disk_size_bytes`, `last_updated_unix_ms`, reglas activas |

---

## Formatos compatibles y consideraciones

- **Texto plano y código fuente (37 extensiones integradas + `extra_text_exts` personalizadas)**: `txt`, `md`, `markdown`, `log`, `csv`, `tsv`, `json`, `toml`, `yaml`, `yml`, `ini`, `cfg`, `conf`, `xml`, `html`, `htm`, `sql`, `sh`, `ps1`, `bat`, `rs`, `py`, `go`, `java`, `js`, `ts`, `jsx`, `tsx`, `c`, `h`, `cpp`, `hpp`, `cs`, `rb`, `php`, `lua`, `vue`. La codificación se detecta automáticamente con `chardetng` (manejando con precisión UTF-8 con BOM y documentos heredados en **GBK** chino).
- **Documentos**:
  - **PDF (`.pdf`)** — Extrae únicamente la capa de texto incrustada mediante `pdf-extract` *(los PDF escaneados compuestos solo por imágenes no se procesan con OCR página por página)*.
  - **Office Open XML (`.docx`, `.xlsx`, `.pptx`)** — Extracción XML en streaming *(no se admiten formatos binarios heredados `.doc` / `.xls` / `.ppt` ni archivos cifrados o protegidos con contraseña)*.
- **Imágenes (OCR sin conexión)**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp` de hasta `20 MB` por archivo mediante `Windows.Media.Ocr` (`TryCreateFromUserProfileLanguages`).
- **Protecciones predeterminadas**: Omite automáticamente `node_modules`, `target`, `.git`, `.venv`, `__pycache__`, directorios ocultos que empiezan por `.`, archivos de más de `20 MB` (configurable) y marcadores deshidratados solo en la nube (OneDrive / iCloud / Synology Drive).

---

## Rendimiento y huella

| Métrica | Resultado medido | Alcance |
|---|---|---|
| **Instalador de Windows (`v1.3.0`)** | **14.66 MiB** (`15,374,023` bytes) | `dowse_1.3.0_x64-setup.exe` publicado (incluye app de escritorio + sidecar CLI/MCP) |
| **Indexación de texto (10 000 archivos / 437.7 MB)** | **10.0–10.6 s** | Línea base verificada de CLI (`v0.7.0`, i7-13700K / 64 GB RAM) |
| **Indexación texto + OCR (15 100 archivos, incl. 5100 imágenes)** | **~46.6 s** (una sola pasada) | Las 5100 imágenes se procesaron con OCR en línea, sin segunda pasada pendiente |
| **Latencia de consulta (índice de 15 100 docs)** | **P50 30.7–161.1 ms · P95 39.1–172.3 ms** | Consultas de una palabra, frases CJK/inglés, AND multipalabra, `ext:` y cero resultados |
| **Memoria de trabajo pico durante la indexación completa** | **~327 MB** | Medida durante la construcción completa del corpus de 15 100 documentos |

*(Nota metodológica: las cifras de corpus proceden de una prueba reproducible de CLI en `dowse v0.7.0` sobre Intel Core i7-13700K / 64 GB RAM antes del esquema `v6`, las reconstrucciones generacionales atómicas y los flujos WinRT en memoria de `v1.3.0`.)*

---

## Privacidad

Tu índice y configuración permanecen estrictamente en tu equipo (`%LOCALAPPDATA%\dowse\data` por defecto, o cualquier carpeta local elegida en Ajustes). Cero solicitudes de red y cero telemetría — verificable en el Monitor de recursos o en cualquier cortafuegos. Cada lanzamiento incluye `checksums.txt` (SHA-256) para comprobar la descarga. Consulta [PRIVACY.md](PRIVACY.md) para más detalles.

## Stack tecnológico

Rust (edición 2024) · [tantivy](https://github.com/quickwit-oss/tantivy) · jieba · chardetng · Tauri 2 · Svelte 5 · `Windows.Media.Ocr` · Win32 (MFT / USN Journal)

## Licencia

Contribuciones e informes de errores bienvenidos en [CONTRIBUTING.md](CONTRIBUTING.md).

Doble licencia bajo [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE), a tu elección.

---

<p align="center">
  Si dowse te ayuda a encontrar antes lo que importa, considera darle una ⭐ en GitHub o <a href="https://github.com/ltspace/dowse/issues">compartir tu opinión</a>.
</p>
