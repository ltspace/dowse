[English](../../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | Español | [Italiano](README.it.md)

<p align="center">
  <img src="../../crates/dowse-app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Logotipo de dowse">
</p>

<h1 align="center">dowse</h1>

<p align="center">
  <strong>Busca dentro de PDF, contratos escaneados, código y capturas de pantalla tan rápido como por nombre de archivo — ~15 MB, 100 % sin conexión, para ti y tus agentes de IA.</strong>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><strong>Descargar v1.4.0 (~15 MB)</strong></a> ·
  <a href="https://lter.space/dowse/en/">Sitio web</a> ·
  <a href="https://lter.space/dowse/en/guide/">Guía de usuario</a> ·
  <a href="#inicio-rápido-en-30-segundos">Configuración MCP</a>
</p>

<p align="center">
  <a href="https://github.com/ltspace/dowse/releases/latest"><img src="https://img.shields.io/github/v/release/ltspace/dowse?style=flat" alt="Última versión"></a>
  <a href="https://github.com/ltspace/dowse/releases"><img src="https://img.shields.io/github/downloads/ltspace/dowse/total?style=flat" alt="Descargas"></a>
  <a href="https://github.com/ltspace/dowse/stargazers"><img src="https://img.shields.io/github/stars/ltspace/dowse?style=flat" alt="Estrellas en GitHub"></a>
  <a href="https://github.com/ltspace/dowse/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ltspace/dowse/ci.yml?style=flat" alt="Estado de CI"></a>
  <a href="#privacidad-y-licencia"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="Licencia"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows&logoColor=white" alt="Plataforma: Windows">
  <a href="https://glama.ai/mcp/servers/ltspace/dowse"><img src="https://glama.ai/mcp/servers/ltspace/dowse/badges/score.svg" alt="Puntuación MCP en Glama"></a>
</p>

<p align="center">
  <img src="../screenshots/demo.gif" alt="Demo en vivo de Dowse: búsqueda instantánea al escribir, vista previa de código resaltada, visor OCR con zoom y ajustes">
</p>

---

## Inicio rápido en 30 segundos

### Aplicación de escritorio (`Alt+\`` en cualquier lugar)

1. Descarga `dowse_*_x64-setup.exe` (`~15 MB`) desde la **[última versión](https://github.com/ltspace/dowse/releases/latest)**.
2. Ejecútalo y pulsa **`Alt+\``** — elige **Desktop / Documents / Downloads** en un clic (o selecciona cualquier carpeta).
3. El instalador **añade automáticamente la CLI `dowse` y el servidor `dowse mcp` a tu `PATH`**.

> [!NOTE]
> El instalador no está firmado digitalmente aún; si aparece Windows SmartScreen, haz clic en **Más información → Ejecutar de todas formas** (o verifica el SHA-256 en `checksums.txt`).

### Conecta tu agente de IA en un comando (`dowse mcp`)

```powershell
claude mcp add --scope user dowse -- dowse mcp
codex mcp add dowse -- dowse mcp
```

<details>
<summary><b>JSON para Cursor / Claude Desktop · Instalación con Cargo · Compilar desde el código fuente</b></summary>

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

**Instalar CLI con Cargo (Rust 1.89+):**

```powershell
cargo install --git https://github.com/ltspace/dowse dowse
```

*(Nota: `crates.io` aloja actualmente `v0.10.0`; instala desde Git para las funciones más recientes.)*

**Compilar escritorio y CLI desde el código fuente (Rust 1.89+ y Node.js LTS):**

```powershell
git clone https://github.com/ltspace/dowse && cd dowse
cargo build --release -p dowse
New-Item -ItemType Directory -Force crates\dowse-app\src-tauri\binaries | Out-Null
Copy-Item target\release\dowse.exe crates\dowse-app\src-tauri\binaries\dowse-x86_64-pc-windows-msvc.exe
cd crates\dowse-app && npm install && npx tauri build
```

</details>

---

## Por qué Dowse: tres cosas que los lanzadores y RAG locales no pueden hacer

### 1. OCR sin conexión en capturas y PDF escaneados — en ~15 MB con `0 B` de modelos

Las capturas guardadas como `Screenshot (42).png` y los contratos PDF escaneados sin capa de texto son invisibles para un lanzador de nombres. Dowse encadena `Windows.Data.Pdf` y `Windows.Media.Ocr` en segundo plano (hasta 25 páginas por archivo) — **sin descargar modelos de varios GB, sin requerir Copilot+ NPU y sin subir nada a la nube**.

<p align="center">
  <img src="../screenshots/demo-ocr-pdf.gif" alt="Demo de dowse localizando un código de error en una captura de Slack mediante OCR y saltando al PDF correspondiente">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../screenshots/ocr-preview.png" alt="Vista previa OCR de imagen con visor zoom 1%-800% y panel OCR resaltado">
      <br><sub><b>Visor Zoom 1 %–800 % y Panel OCR</b> — amplia letra pequeña y copia coincidencias</sub>
    </td>
    <td width="50%" align="center">
      <img src="../screenshots/settings.png" alt="Panel de Ajustes de 3 pestañas de Dowse">
      <br><sub><b>Ajustes de 3 pestañas (<code>Ctrl+,</code>)</b> — temas, editor configurable, multirraíz y MCP</sub>
    </td>
  </tr>
</table>

### 2. Búsqueda de texto completo en `<15 ms` con `Alt+\``, directo a la línea de tu editor

Busca nombres en pinyin chino (`baoxiao`, `bxgf`), CJK, GBK o símbolos de código. Recorre coincidencias dentro del archivo (`Alt+↑/↓`) con insignias exactas `Page N` / `Line N` y pulsa **`Ctrl+Shift+Enter`** para abrir `file:line` directamente en **tu editor elegido**: VS Code, Antigravity IDE, Cursor, Windsurf, Trae, Zed, Sublime Text, Notepad++, IDEs JetBrains o cualquier ejecutable personalizado.

Respeta **`.gitignore` / `.dowseignore`**, limita archivos de texto/log gigantes a los **primeros 32 KB**, omite archivos solo en la nube (OneDrive / iCloud / Synology) e incluye **4 presets JSON compartibles** más verificación en seco con `dowse inspect`.

<p align="center">
  <img src="../screenshots/hero.png" alt="Superposición de dowse con resultados instantáneos, código resaltado y salto directo al editor">
</p>

### 3. Memoria multimodal local para agentes de IA — sin modelos de 1 GB ni fugas de secretos

Deja de malgastar tokens con `grep` a ciegas o pilas vectoriales pesadas. Con `dowse mcp`, tu asistente responde al instante a peticiones como:

- *"Corrige el error de la captura que acabo de guardar."* (`recent_files` en `3.25 ms` + OCR integrado)
- *"Busca la especificación PDF y el código sobre rate limiting."* (`multi_search` RRF en `<10 ms` + anclas `first_line`/`first_page` y lectura por `char_offset`)
- *"Redacta mi resumen semanal con los documentos que edité esta semana."* (prompt integrado `weekly-work-digest`)

**Benchmark real con agentes de IA** *(26 repos · 9.911 documentos indexados · índice de 96,2 MB · mediana en caliente `dowse mcp` stdio)*:

| Tarea del agente | Sin Dowse (PowerShell / `grep`) | Con `dowse mcp` | Mejora |
|---|---|---|---|
| **Búsqueda en 1 repo** *(Rust+Node)* | `25.932 ms` (`Get-ChildItem -Recurse` filtrado; sin filtro se bloquea `23,2 s` antes del 1.er archivo) | **`5,76 ms`** *(busca en los 26 repos a la vez · `1.740 B` / ~394 tok; CLI frío `88,6 ms`)* | **~4.500× más rápido** |
| **Búsqueda en 25–26 repos Git** | `4.789 ms` (bucle `git grep` · `3.857 B` sin ordenar · omite docs y no rastreados) | **`5,76 ms`** *(1 llamada MCP · Top 5 BM25 + `first_line` · `1.740 B`)* | **~830× más rápido · <½ contexto** |
| **Consultas bilingües / sinónimos** *(3x)* | `3+` turnos + deduplicación manual | **`76,13 ms`** *(1 llamada `multi_search` RRF · `2.178 B` / ~502 tok)* | **1 llamada vs 3+ turnos** |
| **Texto dentro de PDF comprimido** | `28,1 ms` · **0 resultados** *(grep no lee flujos PDF)* | **`3,48 ms`** *(`first_page: 1` + extracto · `565 B` / ~105 tok)* | **0 resultados → ancla de página** |
| **230 capturas de pantalla** *(261 MB)* | `14.713 ms` · **0 resultados** *(o ~200k+ tokens de visión en la nube)* | **`4,63 ms`** *(fragmento OCR offline · `810 B` / ~138 tok · 0 subidas)* | **~3.170× más rápido · 99,9%+ ahorro** |

> Acaba con los bloqueos recursivos de PowerShell, reduce tokens inútiles mediante anclas `first_line` / `first_page` y abre el punto ciego de PDFs y capturas 100 % offline.

**Estrictamente de solo lectura y seguro:** `read_file_chunk` solo lee instantáneas indexadas y el **cortafuegos de secretos** bloquea `.env*` (salvo `.env.example`), `.ssh`, `.aws`, `.kube`, `.npmrc`, `terraform.tfstate` y claves privadas (`*.pem`, `*.key`, `id_rsa`) durante la indexación.

---

## Comparativa rápida

| Capacidad | dowse | Everything | Windows Search | RAG local / grep puro |
|---|---|---|---|---|
| **Código abierto y cero telemetría** | ✅ `MIT / Apache-2.0` | ❌ Freeware cerrado | ❌ Integrado SO | ✅ Depende |
| **Texto completo persistente** | ✅ Tantivy BM25 (`<15 ms`) | ⚠️ 1.4 bajo demanda / 1.5α RAM | ⚠️ Según IFilters | ⚠️ Lento o modelos GB |
| **OCR offline (capturas y PDF)** | ✅ WinRT nativo (`0 B` extra) | ❌ Sin OCR | ❌ Casi nulo | ❌ Requiere OCR aparte |
| **Panel con atajo y salto a línea** | ✅ `Alt+\`` + editor configurable | ⚠️ Solo nombres | ⚠️ Tecla `Win` | ❌ Solo CLI / API |
| **MCP para IA y cortafuegos** | ✅ MCP RRF 6 herramientas + `.env*` | ❌ Solo CLI `es` | ❌ Ninguno | ❌ Lee secretos / GPU alta |
| **Huella total** | ✅ **~15 MB** | ✅ Mínima | ✅ Del sistema | ❌ 1 GB+ en modelos |

---

## Referencia (desplegar si es necesario)

<details>
<summary><b>Atajos de teclado y sintaxis de búsqueda</b></summary>

| Atajo | Acción |
|---|---|
| `Alt+\`` | Mostrar / ocultar ventana flotante (configurable) |
| `Ctrl+Shift+Enter` (o clic en `Line N`) | Abrir en `file:line` con tu editor configurado |
| `Alt+↑` / `Alt+↓` | Saltar entre coincidencias (`1 / N`) dentro del archivo |
| `↑` / `↓` / `Enter` | Seleccionar (cruza páginas de 50) / Abrir con app predeterminada |
| `Ctrl+Enter` / `Ctrl+C` | Mostrar en Explorador / Copiar ruta completa |
| `Ctrl+P` / `Ctrl+S` / `Ctrl+D` | Filtrar tipo (`Todos`/`Docs`/`Código`/`Imágenes`) / Orden / Fijar |
| `F11` / `Ctrl+,` / `Ctrl+/` / `Esc` | Maximizar / Ajustes / Hoja de atajos / Cerrar u ocultar |

**Sintaxis compartida (UI, CLI y MCP):**

| Sintaxis | Significado | Ejemplo |
|---|---|---|
| Espacio, `,`, `，` | AND multi-término (comas entre comillas literales) | `presupuesto trimestral`, `"a", "b"` |
| `"..."` | Frase exacta | `"rate limiter"`, `"精确短语"` |
| `text:` / `content:` | Solo cuerpo y OCR (omite solo nombre) | `text:deadline`, `content:"dark mode"` |
| `path:` / `ext:` | Coincidencia en ruta / filtrar extensión | `path:informes ext:md` |
| `mtime:` / `size:` | Fecha de modificación o tamaño (`b`/`kb`/`mb`/`gb`) | `mtime:>=2026-01 size:<500kb` |
| `OR` / `-término` / `NOT` | Disyunción `OR` en mayúsculas / exclusión | `a OR b`, `propuesta -borrador` |
| Pinyin chino | Nombres en pinyin completo o iniciales | `bxgf`, `baoxiao`, `yinhang` |

</details>

<details>
<summary><b>Referencia CLI, presets y formatos compatibles</b></summary>

```powershell
dowse inspect E:\projects --top 10                  # estimación en seco antes de indexar
dowse add E:\projects --gitignore true --ocr false  # añadir raíz con reglas por carpeta
dowse index D:\docs                                 # reconstrucción generacional segura + OCR
dowse roots list                                    # ver/cambiar .gitignore y OCR por raíz
dowse rules preset list                             # code-workspace / docs-archive / hybrid / minimal-clean
dowse rules preset apply code-workspace             # aplicar preset o exportar/importar JSON
dowse rules set --max-text-file-mb 2 --head-only-text-kb 32 --respect-gitignore true --skip-cloud true
dowse search 'text:限流 ext:md,rs'                   # buscar desde terminal
dowse status                                        # ruta del índice, documentos, raíces y reglas
dowse watch                                         # vigilante en primer plano + cola OCR
dowse mcp                                           # servidor MCP de solo lectura por stdio
```

- **Formatos**: PDF (texto + OCR offline de 25 págs. para escaneados), Office Open XML (`docx`/`xlsx`/`pptx` con límites anti-zip-bomb de 32 MB/96 MB), celdas `.ipynb` (omitiendo base64), 78 extensiones de código/config/shaders, archivos sin extensión (`Dockerfile`/`Makefile`/`Justfile`), detección UTF-8 BOM y **GBK** (`chardetng`), y OCR offline para PNG/JPG/WebP/BMP.
- **Protección predeterminada**: omite `.git`, `node_modules`, `target`, `.venv`, `__pycache__`, reglas `.gitignore`/`.dowseignore`, `exclude_exts`, cabecera de 32 KB para texto excedido, marcadores en la nube y `.env*`/claves privadas.

</details>

<details>
<summary><b>Herramientas MCP y métricas de rendimiento</b></summary>

| Herramienta | Propósito | Capacidades |
|---|---|---|
| `multi_search` | Fusión paralela RRF | 1–10 variantes en `<10 ms` (`k=60`), `exclude_ext`/`exclude_path`, `first_line`/`first_page` |
| `recent_files` | Línea temporal | Cambios en `"30m"`/`"24h"`/`"7d"`, `kind="image"`/`"text"`, extractos OCR/texto |
| `search` | BM25 determinista | Sintaxis completa + `path_prefix`, `exclude_path`, `ext`/`exclude_ext`, `first_line`/`first_page` |
| `preview` | Contexto con anclas | Ventanas resaltadas `«»` con `page`, `line` y `char_offset` exactos |
| `read_file_chunk` | Lectura de instantánea | `offset_chars` + `max_chars` (`1..=8000`) solo desde el índice |
| `index_status` | Diagnóstico | Total de documentos, `roots`, tamaño en disco y reglas activas |

Prompts integrados (`Ctrl+,` → `AI / MCP`): `inspect-latest-screenshot`, `weekly-work-digest`, `deep-doc-research`.

| Métrica | Resultado | Notas |
|---|---|---|
| **Instalador Windows (`v1.4.0`)** | **~15 MB** (`0 B` en modelos) | Instalador NSIS (app + sidecar CLI/MCP) |
| **Latencia en caliente** | **`<15 ms` búsqueda · `<10 ms` RRF** | Instantánea Tantivy local (`k=60`) |
| **Construcción texto CLI (10k / 437.7 MB)** | **10.0–10.6 s** | Línea base `v0.7.0` (i7-13700K / 64 GB) |
| **CLI texto + OCR (15.1k, 5.1k PNGs)** | **~46.6 s** (pico **~327 MB** RAM) | Una sola pasada previa al esquema `v6` |

</details>

---

## Privacidad y licencia

Tu índice y ajustes permanecen estrictamente en tu equipo (`%LOCALAPPDATA%\dowse\data`, reubicable en Ajustes), sin red ni telemetría. Consulta [PRIVACY.md](../PRIVACY.md).

Contribuciones bienvenidas en [CONTRIBUTING.md](../../.github/CONTRIBUTING.md). Doble licencia bajo [MIT](../../LICENSE-MIT) o [Apache-2.0](../../LICENSE-APACHE).

---

<p align="center">
  Si dowse te ayuda a encontrar antes lo que importa, considera darle una ⭐ en GitHub o <a href="https://github.com/ltspace/dowse/issues">compartir tu opinión</a>.
</p>
