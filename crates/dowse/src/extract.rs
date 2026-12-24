use std::cell::Cell;
use std::fs;
use std::io::Read;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::rules::IndexRules;

std::thread_local! {
    /// 当前线程是否处于 `extract_text` 的 `catch_unwind` 保护区内（支持嵌套计数）。
    /// 用线程局部标记而不是进程全局开关，确保其它线程上真实发生的 panic 仍会被
    /// panic hook 原样落盘，零跨线程竞争。
    static SUPPRESS_EXTRACT_PANIC: Cell<usize> = const { Cell::new(0) };
}

struct ExtractPanicGuard;

impl ExtractPanicGuard {
    fn enter() -> Self {
        SUPPRESS_EXTRACT_PANIC.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

impl Drop for ExtractPanicGuard {
    fn drop(&mut self) {
        SUPPRESS_EXTRACT_PANIC.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// 当前线程是否正处于文本抽取（如 `pdf-extract` / Office zip 解析）的
/// `catch_unwind` 保护区内。
///
/// Rust 的 `catch_unwind` 仍会先调用进程级 panic hook 再开始栈展开；GUI 日志钩子
/// 或 CLI 钩子可据此跳过这类已被捕获并安全跳过的单文件解析 panic，避免畸形 PDF
/// 把日志文件或 stderr 刷爆，同时不影响其它任何位置的真实崩溃记录。
pub fn is_extract_panic_suppressed() -> bool {
    SUPPRESS_EXTRACT_PANIC.with(|depth| depth.get() > 0)
}

/// 包装进程当前 panic hook，仅静默 [`is_extract_panic_suppressed`] 为 true 时的
/// 已被 `extract_text` 捕获的解析 panic，其余 panic 原样交给原 hook 处理。
pub fn install_quiet_extract_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if is_extract_panic_suppressed() {
            return;
        }
        prev(info);
    }));
}

fn run_caught_extract<F>(f: F) -> Option<String>
where
    F: FnOnce() -> Option<String>,
{
    let _guard = ExtractPanicGuard::enter();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .ok()
        .flatten()
}

/// 按扩展名白名单认定的纯文本文件。
/// 注意：刻意不包含 `env`（`.env`），避免把本地密钥配置默认收进全文索引。
const TEXT_EXTS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "log",
    "csv",
    "tsv",
    "json",
    "toml",
    "yaml",
    "yml",
    "ini",
    "cfg",
    "conf",
    "xml",
    "html",
    "htm",
    "sql",
    "sh",
    "ps1",
    "psm1",
    "psd1",
    "bat",
    "cmd",
    "rs",
    "py",
    "go",
    "java",
    "kt",
    "kts",
    "swift",
    "dart",
    "zig",
    "scala",
    "r",
    "js",
    "mjs",
    "cjs",
    "ts",
    "mts",
    "cts",
    "jsx",
    "tsx",
    "c",
    "h",
    "cpp",
    "hpp",
    "cs",
    "rb",
    "php",
    "lua",
    "vue",
    "svelte",
    "astro",
    "css",
    "scss",
    "sass",
    "less",
    "graphql",
    "gql",
    "proto",
    "tf",
    "tfvars",
    "hcl",
    "nix",
    "cmake",
    "gradle",
    "properties",
    "gitignore",
    "dockerignore",
    "editorconfig",
    "rst",
    "adoc",
    "tex",
    "org",
    "glsl",
    "wgsl",
    "hlsl",
];

/// 无扩展名（或 Rust `Path::extension()` 视为无扩展名的前导点配置文件）但属于常见开发纯文本的文件名（全小写匹配）。
/// 刻意不包含 `.env`。
const EXTENSIONLESS_TEXT_FILES: &[&str] = &[
    "dockerfile",
    "containerfile",
    "makefile",
    "gnumakefile",
    "justfile",
    "procfile",
    "rakefile",
    "gemfile",
    "vagrantfile",
    "jenkinsfile",
    ".gitignore",
    ".dockerignore",
    ".editorconfig",
];

/// 支持抽取的 Office Open XML 格式（docx/xlsx/pptx，本质都是 zip 包）。
/// 老式二进制格式 doc/xls/ppt 不在白名单里，天然被跳过——不做兼容。
const OFFICE_EXTS: &[&str] = &["docx", "xlsx", "pptx"];

/// 单个 Office XML 条目解压后的最大字节数（32 MB）：防止高压缩比 zip 炸弹在外层
/// `.docx`/`.xlsx`/`.pptx` 文件体积未超限时把进程内存撑爆。
const MAX_EXTRACTED_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// 单个 Office 压缩包跨全部工作表/幻灯片累计解压的最大字节数（96 MB）。
const MAX_EXTRACTED_ARCHIVE_BYTES: u64 = 96 * 1024 * 1024;

fn is_extensionless_text_file(path: &Path) -> bool {
    if path.extension().is_some() {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    EXTENSIONLESS_TEXT_FILES.contains(&lower.as_str())
}

/// [`is_extractable_with`]：判定文件是否属于能抽取文本的类型（只看文件名/扩展名，
/// 不读文件，很便宜）。启动对账用它过滤：非文本类型的文件从来不会进索引，
/// 没必要参与三态比对——否则每次对账都把它们当"新增"白跑一趟、还把对账统计数字撑虚。
pub(crate) fn is_extractable_with(path: &Path, rules: &IndexRules) -> bool {
    if crate::secret_guard::is_sensitive_path(path) {
        return false;
    }
    if rules.is_path_ext_excluded(path) {
        return false;
    }
    if crate::secret_guard::is_safe_dotenv_template(path) {
        return true;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return is_extensionless_text_file(path);
    };
    let ext = ext.to_ascii_lowercase();
    ext == "pdf"
        || ext == "ipynb"
        || TEXT_EXTS.contains(&ext.as_str())
        || OFFICE_EXTS.contains(&ext.as_str())
        || rules.is_extra_text_ext(&ext)
}

/// 判断路径是否按纯文本（内建 `TEXT_EXTS`、无扩展名开发文件、安全 `.env.*` 模板或
/// `extra_text_exts`）抽取，用以决定是受限于 `max_text_file_mb` 还是 `max_file_mb`。
pub(crate) fn is_plain_text_path_with(path: &Path, rules: &IndexRules) -> bool {
    if crate::secret_guard::is_safe_dotenv_template(path) {
        return true;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return is_extensionless_text_file(path);
    };
    let ext = ext.to_ascii_lowercase();
    TEXT_EXTS.contains(&ext.as_str()) || rules.is_extra_text_ext(&ext)
}

/// 返回该路径在当前规则下适用的单文件体积上限（字节）：
/// 纯文本/代码/数据类走 `effective_max_text_file_bytes()`，PDF/Office/Notebook 等走 `max_file_bytes()`。
pub(crate) fn max_bytes_for_path(path: &Path, rules: &IndexRules) -> u64 {
    if is_plain_text_path_with(path, rules) {
        rules.effective_max_text_file_bytes()
    } else {
        rules.max_file_bytes()
    }
}

/// 判定给定路径是否属于"超过纯文本上限但应改为只索引头部（前 `head_only_text_kb` KB）"的候选文件。
///
/// 仅针对非敏感、未被 `exclude_exts` 拦截、且按纯文本解析的文件（排除 PDF/Office/Notebook 等
/// 必须整包/整文档解析的格式）。
pub(crate) fn is_head_only_text_candidate(path: &Path, size: u64, rules: &IndexRules) -> bool {
    rules.head_only_text_kb > 0
        && !crate::secret_guard::is_sensitive_path(path)
        && !rules.is_path_ext_excluded(path)
        && is_plain_text_path_with(path, rules)
        && size > max_bytes_for_path(path, rules)
}

/// 从文件里抽出可索引的纯文本。
/// 返回 Option 而不是 Result：抽不出来（不支持的格式/太大/损坏）不算错误，
/// 调用方只需要知道"这个文件没有文本"，跳过即可。
///
/// 体积上限和追加文本扩展名取自进程级当前生效规则（见 `rules` 模块）。
#[cfg(test)]
pub fn extract_text(path: &Path) -> Option<String> {
    extract_text_with(path, &crate::rules::active_rules())
}

/// 抽取文件可索引纯文本的纯函数版：体积上限、追加扩展名、云端占位过滤都从显式规则读，
/// 不碰进程级全局，便于单测和并行重建。
pub(crate) fn extract_text_with(path: &Path, rules: &IndexRules) -> Option<String> {
    if crate::secret_guard::is_sensitive_path(path) {
        return None;
    }
    if crate::cloud::should_skip_path(path, rules) {
        return None;
    }
    if rules.is_path_ext_excluded(path) {
        return None;
    }
    let safe_dotenv_template = crate::secret_guard::is_safe_dotenv_template(path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if !safe_dotenv_template && ext.is_none() && !is_extensionless_text_file(path) {
        return None;
    }

    let meta = fs::metadata(path).ok()?;
    let max_bytes = max_bytes_for_path(path, rules);
    if meta.len() > max_bytes {
        if is_head_only_text_candidate(path, meta.len(), rules) {
            let head_limit = rules.head_only_text_bytes();
            return run_caught_extract(|| read_text_head_smart(path, head_limit));
        }
        return None;
    }

    // 各格式的抽取都可能在底层库里 panic：PDF 走的 `pdf_extract`（及其底层
    // `lopdf`）对某些畸形/深层嵌套的 PDF 不是返回 `Err`，而是内部 `unwrap`/`panic!`；
    // docx/xlsx/pptx 共用的 zip + XML 解析同样可能对畸形输入 panic。而抽取是在
    // 监听/OCR 线程持有共享 `IndexUpdater` 锁时调的：panic 一旦穿过持有的
    // `MutexGuard`，就会把这把共享锁**毒化**，之后所有 `.lock()` 都 panic，连锁
    // 拖垮整条监听 + OCR 管线（对常驻托盘程序是灾难性的）。
    //
    // 这里用 `catch_unwind` 把**任意**格式抽取过程中的 panic 兜成 `None`，让畸形
    // 文件跟其它抽不出文本的文件一样安静跳过。（`updater.rs`/`watch.rs`/
    // `ocr_worker.rs` 那侧的锁也已改成抗毒化的 `unwrap_or_else(|e| e.into_inner())`，
    // 两层防御各自都能兜住。）
    //
    // 注意 `catch_unwind` 只能接住**栈展开式**的 panic（`unwrap`/`panic!` 这类）。
    // 若畸形输入触发深度递归把线程栈撑爆，那是栈溢出，走的是 SIGABRT/进程 abort，
    // `catch_unwind` 接不住，进程仍会整体退出——这一类只能靠上游解析库自身的
    // 递归深度限制来防，不在本函数的兜底范围内。
    let extract_started = std::time::Instant::now();
    let result = run_caught_extract(|| match ext.as_deref() {
        _ if safe_dotenv_template => read_text_smart(path),
        Some("pdf") => extract_pdf(path),
        Some("docx") => extract_docx(path),
        Some("xlsx") => extract_xlsx(path),
        Some("pptx") => extract_pptx(path),
        Some("ipynb") => extract_ipynb(path, max_bytes),
        Some(e) if TEXT_EXTS.contains(&e) => read_text_smart(path),
        // 追加白名单里的扩展名当纯文本读（自动探测编码），跟内建文本类型同路。
        Some(e) if rules.is_extra_text_ext(e) => read_text_smart(path),
        None => read_text_smart(path),
        _ => None,
    });
    let elapsed = extract_started.elapsed();
    if elapsed >= std::time::Duration::from_secs(3) {
        crate::diag::log_warn(
            "extract",
            format!(
                "单文件抽取耗时较长 ({}ms, {} bytes): {}",
                elapsed.as_millis(),
                meta.len(),
                crate::display_path(&path.to_string_lossy())
            ),
        );
    }
    result
}

/// 从 PDF 按页抽文本，页与页之间用 `\n\x0C\n` 分隔（剥除页内可能混入的 `\x0C`，保证
/// `\x0C` 严格对应页边界）。
///
/// 若所有页去掉空白后都为空（常见于纯图片扫描件 PDF，`pdf_extract` 过去会返回 `"\n\n"`），
/// 必须返回 `None`：既避免把空壳写进文本索引，也让扫描件 PDF 自然落入后续系统离线 OCR 管线。
fn extract_pdf(path: &Path) -> Option<String> {
    let pages = pdf_extract::extract_text_by_pages(path).ok()?;
    let cleaned: Vec<String> = pages.into_iter().map(|p| p.replace('\x0C', "")).collect();
    if cleaned.iter().all(|p| p.trim().is_empty()) {
        return None;
    }
    Some(cleaned.join("\n\x0C\n"))
}

/// 抽取 Jupyter Notebook（`.ipynb`，nbformat v4）：仅提取 `cells[].source`（兼容单个字符串或
/// 字符串行数组两种合法形态），彻底跳过 `outputs` 里的 base64 图片/HTML 噪音。
fn extract_ipynb(path: &Path, max_bytes: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return None;
    }
    let json_bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let root: serde_json::Value = serde_json::from_slice(json_bytes).ok()?;
    let cells = root.get("cells")?.as_array()?;

    let mut parts = Vec::new();
    for cell in cells {
        let Some(source) = cell.get("source") else {
            continue;
        };
        let cell_text = match source {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Array(lines) => {
                let mut buf = String::new();
                for (idx, line) in lines.iter().enumerate() {
                    if let Some(s) = line.as_str() {
                        if idx > 0
                            && !buf.is_empty()
                            && !buf.ends_with('\n')
                            && !s.starts_with('\n')
                        {
                            buf.push('\n');
                        }
                        buf.push_str(s);
                    }
                }
                buf
            }
            _ => continue,
        };
        if !cell_text.trim().is_empty() {
            parts.push(cell_text.trim_matches(['\r', '\n']).to_string());
        }
    }

    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

enum ZipEntryRead {
    Ok(Vec<u8>),
    Oversize,
    IoErr,
}

/// 受单条目上限和整包剩余预算双重约束地读取一个 zip 条目。
/// 先检查 zip 头声明的 `entry.size()` 快速拦截诚实的超大条目，同时始终套上
/// `take(limit + 1)` 防止伪造未压缩大小的 zip 炸弹绕过头部检查。
fn read_zip_entry_capped<R: Read>(
    mut entry: zip::read::ZipFile<'_, R>,
    entry_limit: u64,
    remaining_archive_budget: &mut u64,
) -> ZipEntryRead {
    let limit = entry_limit.min(*remaining_archive_budget);
    if entry.size() > limit {
        return ZipEntryRead::Oversize;
    }
    let mut bytes = Vec::new();
    let read_res = (&mut entry)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes);
    let read_len = bytes.len() as u64;
    if read_len > limit {
        return ZipEntryRead::Oversize;
    }
    if read_res.is_err() {
        return ZipEntryRead::IoErr;
    }
    *remaining_archive_budget -= read_len;
    ZipEntryRead::Ok(bytes)
}

/// 打开一个 zip 包里的单个条目，读成字节。条目不存在/包本身打不开（损坏、
/// 加密）/解压体积超过上限都走 None——密码保护或高压缩比炸弹的 Office 文件都在这里
/// 安全跳过，不会 panic 或 OOM。
fn read_zip_entry(path: &Path, entry_name: &str) -> Option<Vec<u8>> {
    read_zip_entry_with_limit(path, entry_name, MAX_EXTRACTED_ENTRY_BYTES)
}

fn read_zip_entry_with_limit(path: &Path, entry_name: &str, entry_limit: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let entry = archive.by_name(entry_name).ok()?;
    let mut budget = entry_limit;
    match read_zip_entry_capped(entry, entry_limit, &mut budget) {
        ZipEntryRead::Ok(bytes) => Some(bytes),
        ZipEntryRead::Oversize | ZipEntryRead::IoErr => None,
    }
}

/// docx 是一个 zip 包，正文全部在 word/document.xml 里，文本节点是 `<w:t>`。
/// 段落 `<w:p>` 闭合时补一个换行，避免不同段落的文字连成一整块无法阅读。
fn extract_docx(path: &Path) -> Option<String> {
    let xml = read_zip_entry(path, "word/document.xml")?;
    let text = extract_tagged_text(&xml, b"t", Some(b"p"));
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// xlsx 的单元格文本绝大多数不直接存在 sheet 里，而是去重后存进
/// xl/sharedStrings.xml，sheet 里只留索引号；覆盖不了共享字符串表的是
/// 内联字符串（`<c t="inlineStr"><is><t>...</t></is></c>`），直接写在各
/// xl/worksheets/sheet*.xml 里，两处都要读。两处的文本节点本地名都是 `<t>`。
fn extract_xlsx(path: &Path) -> Option<String> {
    extract_xlsx_with_limits(path, MAX_EXTRACTED_ENTRY_BYTES, MAX_EXTRACTED_ARCHIVE_BYTES)
}

fn extract_xlsx_with_limits(path: &Path, entry_limit: u64, archive_limit: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut remaining_budget = archive_limit;

    let mut text = String::new();

    if let Ok(entry) = archive.by_name("xl/sharedStrings.xml") {
        match read_zip_entry_capped(entry, entry_limit, &mut remaining_budget) {
            ZipEntryRead::Ok(bytes) => {
                text.push_str(&extract_tagged_text(&bytes, b"t", None));
                text.push('\n');
            }
            ZipEntryRead::Oversize => return None,
            ZipEntryRead::IoErr => {}
        }
    }

    let sheet_names: Vec<String> = archive
        .file_names()
        .filter_map(Result::ok)
        .filter(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"))
        .map(|n| n.into_owned())
        .collect();
    for name in sheet_names {
        let Ok(entry) = archive.by_name(&name) else {
            continue;
        };
        let bytes = match read_zip_entry_capped(entry, entry_limit, &mut remaining_budget) {
            ZipEntryRead::Ok(bytes) => bytes,
            ZipEntryRead::Oversize => return None,
            ZipEntryRead::IoErr => continue,
        };
        text.push_str(&extract_tagged_text(&bytes, b"t", None));
        text.push('\n');
    }

    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// pptx 每页幻灯片是独立的 ppt/slides/slideN.xml，文本 run 是 `<a:t>`，
/// 本地名同样是 `t`。幻灯片之间补空行分隔。
fn extract_pptx(path: &Path) -> Option<String> {
    extract_pptx_with_limits(path, MAX_EXTRACTED_ENTRY_BYTES, MAX_EXTRACTED_ARCHIVE_BYTES)
}

fn extract_pptx_with_limits(path: &Path, entry_limit: u64, archive_limit: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut remaining_budget = archive_limit;

    let mut slide_names: Vec<String> = archive
        .file_names()
        .filter_map(Result::ok)
        .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .map(|n| n.into_owned())
        .collect();
    slide_names.sort();

    let mut text = String::new();
    for name in slide_names {
        let Ok(entry) = archive.by_name(&name) else {
            continue;
        };
        let bytes = match read_zip_entry_capped(entry, entry_limit, &mut remaining_budget) {
            ZipEntryRead::Ok(bytes) => bytes,
            ZipEntryRead::Oversize => return None,
            ZipEntryRead::IoErr => continue,
        };
        text.push_str(&extract_tagged_text(&bytes, b"t", Some(b"p")));
        text.push('\n');
    }

    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 流式扫一遍 XML 事件，抠出本地标签名匹配 text_tag 的节点里的文本
/// （按本地名匹配、忽略命名空间前缀，`w:t`/`a:t`/无前缀的 `t` 都能命中）。
/// 不建 DOM 树：Office XML 展开后可能几十万字符，没必要整棵放内存。
/// para_tag 给定时，每闭合一个该标签就补换行，用来标记段落/幻灯片内的换行边界。
/// XML 本身损坏时中途跳出循环，返回已经攒到的文本——调用方那层再统一按
/// "抽不出内容就是 None" 处理，不在这里 panic 或者往外抛错误。
fn extract_tagged_text(xml: &[u8], text_tag: &[u8], para_tag: Option<&[u8]>) -> String {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);

    let mut out = String::new();
    let mut in_text = false;

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                if e.local_name().as_ref() == text_tag {
                    in_text = true;
                }
            }
            Ok(Event::Text(t)) => {
                if in_text
                    && let Ok(decoded) = t.decode()
                    && let Ok(unescaped) = quick_xml::escape::unescape(&decoded)
                {
                    out.push_str(&unescaped);
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name();
                if name.as_ref() == text_tag {
                    in_text = false;
                } else if para_tag.is_some_and(|p| name.as_ref() == p) {
                    out.push('\n');
                }
            }
            Ok(Event::Empty(e)) => {
                if para_tag.is_some_and(|p| e.local_name().as_ref() == p) {
                    out.push('\n');
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    out
}

/// 读文本文件，自动探测编码。
/// Windows 上的中文 txt 很多是 GBK 而不是 UTF-8，直接按 UTF-8 读会变乱码，
/// 所以先用 chardetng 猜编码，再用 encoding_rs 解码成 UTF-8。
fn read_text_smart(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    decode_text_smart(&bytes)
}

/// 仅读取文件开头的至多 `max_head_bytes` 字节并智能探测编码（绝不整文件读入内存），
/// 用于超大 CSV/JSON/日志等纯文本文件的"仅索引文件名 + 头部样本"模式。
fn read_text_head_smart(path: &Path, max_head_bytes: u64) -> Option<String> {
    if max_head_bytes == 0 {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::with_capacity(max_head_bytes.min(64 * 1024) as usize);
    file.take(max_head_bytes).read_to_end(&mut bytes).ok()?;

    // 如果末尾正好把多字节 UTF-8/GBK 字符从中间腰斩，decode_text_smart 末尾最多产生
    // 1 个替换符或截断在行尾；若后半段存在换行符，优先裁到最后一个完整行边界，
    // 保证 CSV/日志不会出现半截残行，同时保留单行压缩 JSON 的完整前缀。
    let has_utf16_bom = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
    if !has_utf16_bom && bytes.iter().all(|&b| b == 0) {
        return None;
    }
    let mut text = decode_text_smart(&bytes)?;
    if let Some(pos) = text.rfind('\n')
        && pos >= text.len() / 2
    {
        text.truncate(pos);
    }
    if text.trim().is_empty() {
        return None;
    }
    Some(text)
}

fn decode_text_smart(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }

    // 优先跳过 UTF-32 BOM：UTF-32LE 前两字节与 UTF-16LE BOM 相同，必须先排除，
    // 否则 encoding_rs::Encoding::for_bom 会误判为 UTF-16LE 并混入成对 NUL。
    if bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) || bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF])
    {
        return None;
    }

    // 1) BOM 精准探测：chardetng 不识别 UTF-16LE / UTF-16BE，Windows 下常见于
    // PowerShell Out-File、.reg、SQL/日志等文件。
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let payload = &bytes[bom_len..];
        if enc == encoding_rs::UTF_16LE || enc == encoding_rs::UTF_16BE {
            let aligned = &payload[..payload.len() & !1];
            if aligned.is_empty() {
                return None;
            }
            let (text, _) = enc.decode_without_bom_handling(aligned);
            if text.contains('\0') || text.trim().is_empty() {
                return None;
            }
            return Some(text.into_owned());
        }
        if enc == encoding_rs::UTF_8 {
            if payload.contains(&0) && payload.iter().any(|&b| b != 0) {
                return None;
            }
            let (text, _) = encoding_rs::UTF_8.decode_without_bom_handling(payload);
            return Some(text.into_owned());
        }
    }

    // 2) 无 BOM UTF-16LE / UTF-16BE 启发式识别：前 8KB 偶数对齐样本里若一侧字节
    // 严格无 NUL、另一侧高比例为 NUL 且配对字节多为可打印 ASCII/空白，按 UTF-16 解码。
    let sample_len = bytes.len().min(8192) & !1;
    if sample_len >= 4 {
        let sample = &bytes[..sample_len];
        if sample.contains(&0) {
            let pairs = sample_len / 2;
            let mut even_zeros = 0usize;
            let mut odd_zeros = 0usize;
            let mut even_ascii = 0usize;
            let mut odd_ascii = 0usize;
            for chunk in sample.chunks_exact(2) {
                let (b0, b1) = (chunk[0], chunk[1]);
                if b0 == 0 {
                    even_zeros += 1;
                }
                if b1 == 0 {
                    odd_zeros += 1;
                }
                if matches!(b0, b'\t' | b'\n' | b'\r' | 0x20..=0x7E) {
                    even_ascii += 1;
                }
                if matches!(b1, b'\t' | b'\n' | b'\r' | 0x20..=0x7E) {
                    odd_ascii += 1;
                }
            }
            if even_zeros == 0 && odd_zeros * 10 >= pairs * 5 && even_ascii * 10 >= odd_zeros * 8 {
                let aligned = &bytes[..bytes.len() & !1];
                let (text, _) = encoding_rs::UTF_16LE.decode_without_bom_handling(aligned);
                if !text.contains('\0') && !text.trim().is_empty() {
                    return Some(text.into_owned());
                }
            }
            if odd_zeros == 0 && even_zeros * 10 >= pairs * 5 && odd_ascii * 10 >= even_zeros * 8 {
                let aligned = &bytes[..bytes.len() & !1];
                let (text, _) = encoding_rs::UTF_16BE.decode_without_bom_handling(aligned);
                if !text.contains('\0') && !text.trim().is_empty() {
                    return Some(text.into_owned());
                }
            }
        }
    }

    // 3) 混合二进制 NUL 守卫：拒绝披着 .log/.cfg/.ini 等后缀的 SQLite/崩溃转储/二进制文件，
    // 同时保留纯全零稀疏文件在 read_text_smart 中与既有单测语义一致。
    let probe = &bytes[..bytes.len().min(8192)];
    if probe.contains(&0) && bytes.iter().any(|&b| b != 0) {
        return None;
    }

    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, chardetng::Utf8Detection::Allow);

    let (text, _, had_errors) = encoding.decode(bytes);
    if had_errors && encoding != encoding_rs::UTF_8 {
        // 猜错编码时宁可退回 UTF-8 有损解码，也不索引一堆乱码词条
        return Some(String::from_utf8_lossy(bytes).into_owned());
    }
    Some(text.into_owned())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;

    /// 程序化拼一个最小合法 zip 包，条目名到内容的映射即够——
    /// Office 文件本质就是 zip，抽取只关心我们读的那几个条目存在且是合法 XML。
    fn write_zip(path: &Path, entries: &[(&str, &str)]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        for (name, content) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn extracts_docx_paragraph_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.docx");
        let document_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>季度对账哨兵词</w:t></w:r></w:p>
    <w:p><w:r><w:t>quarterly-sentinel</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
        write_zip(&path, &[("word/document.xml", document_xml)]);

        let text = extract_text(&path).expect("docx 应能抽出文本");
        assert!(text.contains("季度对账哨兵词"));
        assert!(text.contains("quarterly-sentinel"));
    }

    #[test]
    fn extracts_xlsx_shared_and_inline_strings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.xlsx");
        let shared_strings = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1">
  <si><t>季度对账哨兵词</t></si>
</sst>"#;
        let sheet1 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="inlineStr"><is><t>quarterly-sentinel</t></is></c>
    </row>
  </sheetData>
</worksheet>"#;
        write_zip(
            &path,
            &[
                ("xl/sharedStrings.xml", shared_strings),
                ("xl/worksheets/sheet1.xml", sheet1),
            ],
        );

        let text = extract_text(&path).expect("xlsx 应能抽出文本");
        assert!(text.contains("季度对账哨兵词"));
        assert!(text.contains("quarterly-sentinel"));
    }

    #[test]
    fn extracts_pptx_slide_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.pptx");
        let slide1 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp><p:txBody><a:p><a:r><a:t>季度对账哨兵词</a:t></a:r></a:p></p:txBody></p:sp>
      <p:sp><p:txBody><a:p><a:r><a:t>quarterly-sentinel</a:t></a:r></a:p></p:txBody></p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;
        write_zip(&path, &[("ppt/slides/slide1.xml", slide1)]);

        let text = extract_text(&path).expect("pptx 应能抽出文本");
        assert!(text.contains("季度对账哨兵词"));
        assert!(text.contains("quarterly-sentinel"));
    }

    #[test]
    fn corrupted_docx_is_skipped_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.docx");
        fs::write(&path, b"this is not a zip file at all").unwrap();

        assert!(extract_text(&path).is_none());
    }

    // --- 编码探测（read_text_smart）---

    #[test]
    fn gbk_encoded_chinese_txt_is_decoded_to_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gbk_sample.txt");
        // 一段足够长的中文，探测器才有把握判成 GBK 而不是别的单字节编码。
        let content = "这是一段用于编码探测的中文测试文本，\
包含足够多的汉字以便字符集识别器把它判定为国标编码而不是别的编码，\
季度对账哨兵词也在这里出现。";
        let (gbk_bytes, _, unmappable) = encoding_rs::GBK.encode(content);
        assert!(!unmappable, "测试文本应能完整编码成 GBK");
        fs::write(&path, &gbk_bytes).unwrap();

        let text = read_text_smart(&path).expect("GBK 文件应能解码出文本");
        assert!(text.contains("季度对账哨兵词"), "应还原出原始中文: {text}");
        assert!(text.contains("国标编码"));
    }

    #[test]
    fn utf8_bom_file_is_decoded_without_leading_bom_char() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bom_sample.txt");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("带 BOM 的内容 marker-bom".as_bytes());
        fs::write(&path, &bytes).unwrap();

        let text = read_text_smart(&path).expect("带 BOM 的 UTF-8 文件应能解码");
        assert!(text.contains("marker-bom"));
        assert!(text.contains("带 BOM 的内容"));
        assert!(!text.starts_with('\u{FEFF}'), "BOM 应被剥掉，不进正文");
    }

    #[test]
    fn empty_text_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty_sample.txt");
        fs::write(&path, b"").unwrap();
        assert!(read_text_smart(&path).is_none());
    }

    #[test]
    fn file_over_size_limit_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversized_sample.txt");
        let rules = IndexRules::default();
        // 用 set_len 造一个刚超过上限的稀疏文件，只撑大小、不真写 20MB 数据。
        let f = fs::File::create(&path).unwrap();
        f.set_len(rules.max_file_bytes() + 1).unwrap();
        drop(f);
        assert!(
            extract_text_with(&path, &rules).is_none(),
            "超过体积上限的文件应被跳过"
        );
    }

    #[test]
    fn custom_lower_size_limit_skips_file_default_would_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mid.txt");
        // 造一个 2MB 的文件：默认 20MB 上限下能抽取，但把上限调到 1MB 就该跳过。
        let f = fs::File::create(&path).unwrap();
        f.set_len(2 * 1024 * 1024).unwrap();
        drop(f);

        let default_rules = IndexRules::default();
        assert!(
            extract_text_with(&path, &default_rules).is_some(),
            "默认 20MB 上限下 2MB 文件应能抽取"
        );

        let tight = IndexRules {
            max_file_mb: 1,
            ..IndexRules::default()
        };
        assert!(
            extract_text_with(&path, &tight).is_none(),
            "上限收紧到 1MB 后 2MB 文件应被跳过"
        );
    }

    #[test]
    fn extra_text_ext_becomes_extractable_and_reads_as_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.customext");
        fs::write(&path, "追加扩展名内容 extra-ext-marker").unwrap();

        let default_rules = IndexRules::default();
        assert!(
            !is_extractable_with(&path, &default_rules),
            "默认规则下 .customext 不是可抽取类型"
        );
        assert!(
            extract_text_with(&path, &default_rules).is_none(),
            "默认规则下 .customext 抽不出文本"
        );

        let with_custom = IndexRules {
            extra_text_exts: vec!["customext".into()],
            ..IndexRules::default()
        };
        assert!(
            is_extractable_with(&path, &with_custom),
            "追加 customext 后 .customext 应算可抽取"
        );
        let text = extract_text_with(&path, &with_custom).expect("追加 customext 后应能抽出文本");
        assert!(text.contains("extra-ext-marker"));
    }

    #[test]
    fn exclude_exts_blocks_builtin_and_extra_text_exts() {
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("dump.CSV");
        let log_path = dir.path().join("app.log");
        let custom_path = dir.path().join("note.custom");
        let md_path = dir.path().join("keep.md");
        fs::write(&csv_path, "col1,col2\n1,2\n").unwrap();
        fs::write(&log_path, "INFO started\n").unwrap();
        fs::write(&custom_path, "custom content\n").unwrap();
        fs::write(&md_path, "# keep me\n").unwrap();

        let rules = IndexRules {
            exclude_exts: vec!["csv".into(), "log".into(), "custom".into()],
            extra_text_exts: vec!["custom".into()],
            ..IndexRules::default()
        };

        assert!(!is_extractable_with(&csv_path, &rules));
        assert!(extract_text_with(&csv_path, &rules).is_none());
        assert!(!is_extractable_with(&log_path, &rules));
        assert!(extract_text_with(&log_path, &rules).is_none());
        // exclude_exts 优先级高于 extra_text_exts
        assert!(!is_extractable_with(&custom_path, &rules));
        assert!(extract_text_with(&custom_path, &rules).is_none());
        assert!(is_extractable_with(&md_path, &rules));
        assert!(extract_text_with(&md_path, &rules).is_some());
    }

    #[test]
    fn max_text_file_mb_caps_plain_text_without_affecting_ipynb() {
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("big.csv");
        let f = fs::File::create(&csv_path).unwrap();
        f.set_len(2 * 1024 * 1024).unwrap();
        drop(f);

        // 造一个 >1 MB 但 <20 MB 的 .ipynb：非纯文本格式应走 max_file_mb 而非 max_text_file_mb。
        let ipynb_path = dir.path().join("large_notebook.ipynb");
        let padding = "x".repeat(1_200_000);
        let nb = format!(
            r#"{{"cells":[{{"cell_type":"markdown","source":["notebook-ok-marker"],"outputs":[]}},{{"cell_type":"code","source":["keep"],"outputs":[{{"text":["{padding}"]}}]}}],"nbformat":4}}"#
        );
        fs::write(&ipynb_path, nb).unwrap();
        assert!(fs::metadata(&ipynb_path).unwrap().len() > 1024 * 1024);

        let rules = IndexRules {
            max_file_mb: 20,
            max_text_file_mb: Some(1),
            ..IndexRules::default()
        };

        assert_eq!(max_bytes_for_path(&csv_path, &rules), 1024 * 1024);
        assert_eq!(max_bytes_for_path(&ipynb_path, &rules), 20 * 1024 * 1024);
        assert!(extract_text_with(&csv_path, &rules).is_none());
        let extracted = extract_text_with(&ipynb_path, &rules)
            .expect("大于 1MB 但小于 20MB 的 ipynb 不应被 max_text_file_mb 拦截");
        assert!(extracted.contains("notebook-ok-marker"));
    }

    #[test]
    fn oversized_plain_text_indexes_only_head_when_enabled_and_skips_when_zero() {
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("huge_export.csv");
        let mut payload = String::from("user_id,account_email,header_sentinel\n");
        for i in 0..40_000 {
            payload.push_str(&format!("{i},user{i}@example.com,row_payload_padding\n"));
        }
        payload.push_str("99999,tail@example.com,TAIL_ONLY_MARKER_SHOULD_NOT_APPEAR\n");
        fs::write(&csv_path, &payload).unwrap();
        assert!(fs::metadata(&csv_path).unwrap().len() > 1024 * 1024);

        let head_rules = IndexRules {
            max_file_mb: 20,
            max_text_file_mb: Some(1),
            head_only_text_kb: 32,
            ..IndexRules::default()
        };
        assert!(is_head_only_text_candidate(
            &csv_path,
            fs::metadata(&csv_path).unwrap().len(),
            &head_rules
        ));
        let head = extract_text_with(&csv_path, &head_rules)
            .expect("开启 head_only_text_kb 后超大 CSV 应仅抽取头部样本");
        assert!(head.len() <= 32 * 1024);
        assert!(head.contains("header_sentinel"));
        assert!(!head.contains("TAIL_ONLY_MARKER_SHOULD_NOT_APPEAR"));

        let skip_rules = IndexRules {
            head_only_text_kb: 0,
            ..head_rules
        };
        assert!(!is_head_only_text_candidate(
            &csv_path,
            fs::metadata(&csv_path).unwrap().len(),
            &skip_rules
        ));
        assert!(
            extract_text_with(&csv_path, &skip_rules).is_none(),
            "head_only_text_kb = 0 时超限纯文本应直接跳过"
        );
    }

    #[test]
    fn misdetected_encoding_falls_back_to_lossy_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("misdetect_sample.txt");
        // 先放一大段合法 GBK 中文，让探测器有把握判成 GBK；结尾附一个非法的 GBK
        // 多字节序列（0x81 是前导字节，0x20 不是合法后继），逼 encoding_rs 解码时
        // had_errors=true，从而走 read_text_smart 里"猜错后有损回退"那条分支。
        let (gbk, _, _) = encoding_rs::GBK
            .encode("编码探测有损回退分支覆盖用例需要一段足够长的国标中文来稳定命中 GBK 判定");
        let mut buf = b"FALLBACK_MARKER_".to_vec();
        buf.extend_from_slice(&gbk);
        buf.extend_from_slice(&[0x81, 0x20]);
        fs::write(&path, &buf).unwrap();

        let text = read_text_smart(&path).expect("回退分支也要返回 Some");
        // 有损回退把整段字节当 UTF-8 读：ASCII 前缀存活，GBK 中文变成替换符，
        // 因此不会出现正确解出来的中文——以此证明走的是回退而非正常 GBK 解码。
        assert!(text.contains("FALLBACK_MARKER_"));
        assert!(
            !text.contains("国标中文"),
            "若走了正常 GBK 解码就会出现真中文，说明没命中回退分支: {text}"
        );
    }

    #[test]
    fn utf16_bom_and_bomless_text_decode_cleanly_while_binary_nul_is_rejected() {
        let dir = tempfile::tempdir().unwrap();

        // 1) UTF-16LE with BOM (Chinese + ASCII)
        let le_content = "Windows 注册表导出的中文条目 utf16le-sentinel";
        let mut le_bytes = vec![0xFF, 0xFE];
        for unit in le_content.encode_utf16() {
            le_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let le_path = dir.path().join("export_le.reg");
        fs::write(&le_path, &le_bytes).unwrap();
        let le_text = read_text_smart(&le_path).expect("UTF-16LE BOM 应正确解码");
        assert!(le_text.contains("utf16le-sentinel"));
        assert!(le_text.contains("Windows 注册表导出的中文条目"));
        assert!(!le_text.contains('\0'));

        // 2) UTF-16BE with BOM
        let be_content = "UTF16BE 日志内容 utf16be-sentinel";
        let mut be_bytes = vec![0xFE, 0xFF];
        for unit in be_content.encode_utf16() {
            be_bytes.extend_from_slice(&unit.to_be_bytes());
        }
        let be_path = dir.path().join("export_be.log");
        fs::write(&be_path, &be_bytes).unwrap();
        let be_text = read_text_smart(&be_path).expect("UTF-16BE BOM 应正确解码");
        assert!(be_text.contains("utf16be-sentinel"));
        assert!(be_text.contains("日志内容"));
        assert!(!be_text.contains('\0'));

        // 3) BOM-less UTF-16LE ASCII text
        let bomless_content = "INFO service started cleanly bomless-utf16-ok\r\n";
        let mut bomless_bytes = Vec::new();
        for unit in bomless_content.encode_utf16() {
            bomless_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let bomless_path = dir.path().join("bomless.log");
        fs::write(&bomless_path, &bomless_bytes).unwrap();
        let bomless_text = read_text_smart(&bomless_path).expect("无 BOM UTF-16LE 应能启发式解码");
        assert!(bomless_text.contains("bomless-utf16-ok"));
        assert!(!bomless_text.contains('\0'));

        // 4) read_text_head_smart on oversized UTF-16LE CSV/log
        let mut big_le = vec![0xFF, 0xFE];
        let mut big_str = String::from("id,msg,utf16-head-sentinel\n");
        for i in 0..4000 {
            big_str.push_str(&format!("{i},row_payload_value\n"));
        }
        for unit in big_str.encode_utf16() {
            big_le.extend_from_slice(&unit.to_le_bytes());
        }
        let big_le_path = dir.path().join("big_le.log");
        fs::write(&big_le_path, &big_le).unwrap();
        let head = read_text_head_smart(&big_le_path, 4096).expect("UTF-16LE 头部样本应能解码");
        assert!(head.contains("utf16-head-sentinel"));
        assert!(!head.contains('\0'));

        // 5) Mixed binary file wearing .log extension should return None
        let bin_path = dir.path().join("DumpStack.log");
        fs::write(
            &bin_path,
            b"SQLite format 3\0\x10\0\x01\x01\0@  \0\0\x01\x02",
        )
        .unwrap();
        assert!(read_text_smart(&bin_path).is_none());

        // 6) UTF-32LE BOM must not be misread as UTF-16LE
        let utf32_path = dir.path().join("utf32.txt");
        fs::write(&utf32_path, b"\xFF\xFE\x00\x00A\x00\x00\x00").unwrap();
        assert!(read_text_smart(&utf32_path).is_none());
    }

    // --- 畸形 Office 文件 ---

    #[test]
    fn docx_missing_document_entry_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no_document.docx");
        // 合法 zip，但缺少 word/document.xml 这个正文条目。
        write_zip(&path, &[("docProps/core.xml", "<coreProperties/>")]);
        assert!(extract_text(&path).is_none());
    }

    #[test]
    fn docx_with_truncated_xml_keeps_text_before_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("truncated.docx");
        // 正文先给一段合法内容，再接一个对不上的结束标签，触发 XML 解析中途出错
        // （extract_tagged_text 里的 Err(_) => break 兜底分支）。
        let document_xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>partial-before-corruption</w:t></w:r></w:p></w:bogusEnd>"#;
        write_zip(&path, &[("word/document.xml", document_xml)]);

        let text = extract_text(&path).expect("损坏前已抽到的文本应保留");
        assert!(text.contains("partial-before-corruption"));
    }

    #[test]
    fn whitespace_only_docx_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blank.docx");
        let document_xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>    </w:t></w:r></w:p></w:body></w:document>"#;
        write_zip(&path, &[("word/document.xml", document_xml)]);
        assert!(extract_text(&path).is_none());
    }

    #[test]
    fn xlsx_skips_unreadable_sheet_and_processes_the_rest() {
        use zip::CompressionMethod;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("partial_sheets.xlsx");

        // sheet1 用 Stored（不压缩）写入，稍后直接改坏它的明文字节，读取时 CRC
        // 校验失败 → read_to_end 返回 Err → 命中 extract_xlsx 里的 continue 分支。
        // sheet2 正常，验证坏掉一个 sheet 不影响其它 sheet 的抽取。
        {
            let file = fs::File::create(&path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file("xl/worksheets/sheet1.xml", stored).unwrap();
            zip.write_all(
                br#"<worksheet><sheetData><row><c t="inlineStr"><is><t>CORRUPTME_SHEET1_UNIQUE</t></is></c></row></sheetData></worksheet>"#,
            )
            .unwrap();
            zip.start_file("xl/worksheets/sheet2.xml", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(
                br#"<worksheet><sheetData><row><c t="inlineStr"><is><t>survivor-sheet2-text</t></is></c></row></sheetData></worksheet>"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }

        // 把 sheet1 的 Stored 明文里某个字节改掉，让它和存档记录的 CRC 对不上。
        let mut raw = fs::read(&path).unwrap();
        let needle = b"CORRUPTME_SHEET1_UNIQUE";
        let pos = raw
            .windows(needle.len())
            .position(|w| w == needle)
            .expect("应能在 zip 明文里找到 sheet1 的标记");
        raw[pos] ^= 0xFF;
        fs::write(&path, &raw).unwrap();

        let text = extract_text(&path).expect("坏掉一个 sheet 后其它 sheet 仍应产出文本");
        assert!(
            text.contains("survivor-sheet2-text"),
            "健康 sheet 的文本应被抽出"
        );
        assert!(
            !text.contains("CORRUPTME_SHEET1_UNIQUE"),
            "坏掉的 sheet 内容不应出现在结果里"
        );
    }

    #[test]
    fn caught_extract_panic_suppresses_only_during_current_thread_extraction() {
        assert!(!is_extract_panic_suppressed());

        let result = run_caught_extract(|| {
            assert!(is_extract_panic_suppressed());
            // 其它线程上的真实 panic 不受当前线程的抽取抑制影响。
            let other_thread_suppressed = std::thread::spawn(is_extract_panic_suppressed)
                .join()
                .unwrap();
            assert!(!other_thread_suppressed);
            panic!("simulated pdf-extract unsupported encoding UniGB-UCS2-H");
        });

        assert!(result.is_none());
        assert!(
            !is_extract_panic_suppressed(),
            "unwind 结束后线程局部抑制标记必须自动恢复"
        );
    }

    // --- Office ZIP 解压上限（防 zip 炸弹）---

    #[test]
    fn high_compression_oversized_docx_and_xlsx_entries_are_capped_and_skipped() {
        let dir = tempfile::tempdir().unwrap();

        // 构造一段超过 32 MB（MAX_EXTRACTED_ENTRY_BYTES）的高度重复 XML：
        // Deflate 压缩后落盘只有几十 KB（远小于 20 MB 外层文件大小阈值），但解压体积超限。
        let body_repeat = (MAX_EXTRACTED_ENTRY_BYTES as usize) + 64 * 1024;
        let mut huge_xml = String::with_capacity(body_repeat + 128);
        huge_xml.push_str("<w:document xmlns:w=\"urn:w\"><w:body><w:p><w:r><w:t>");
        huge_xml.push_str(&"A".repeat(body_repeat));
        huge_xml.push_str("</w:t></w:r></w:p></w:body></w:document>");

        let docx_path = dir.path().join("zip_bomb.docx");
        write_zip(&docx_path, &[("word/document.xml", &huge_xml)]);
        assert!(
            fs::metadata(&docx_path).unwrap().len() < 1024 * 1024,
            "压缩后外层体积应远低于单文件上限"
        );
        assert!(
            extract_text(&docx_path).is_none(),
            "解压超过 32MB 的 docx 条目必须安全跳过，返回 None"
        );

        let mut huge_sheet = String::with_capacity(body_repeat + 128);
        huge_sheet.push_str("<worksheet><sheetData><row><c t=\"inlineStr\"><is><t>");
        huge_sheet.push_str(&"B".repeat(body_repeat));
        huge_sheet.push_str("</t></is></c></row></sheetData></worksheet>");

        let xlsx_path = dir.path().join("zip_bomb.xlsx");
        write_zip(
            &xlsx_path,
            &[
                (
                    "xl/sharedStrings.xml",
                    "<sst><si><t>normal-header</t></si></sst>",
                ),
                ("xl/worksheets/sheet1.xml", &huge_sheet),
            ],
        );
        assert!(
            extract_text(&xlsx_path).is_none(),
            "包含超限 sheet 条目的 xlsx 必须安全跳过，返回 None"
        );
    }

    #[test]
    fn xlsx_cumulative_archive_budget_caps_multi_sheet_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let xlsx_path = dir.path().join("multi_sheet_bomb.xlsx");

        let sheet_payload = format!(
            "<worksheet><sheetData><row><c t=\"inlineStr\"><is><t>{}</t></is></c></row></sheetData></worksheet>",
            "S".repeat(3000)
        );
        write_zip(
            &xlsx_path,
            &[
                ("xl/worksheets/sheet1.xml", &sheet_payload),
                ("xl/worksheets/sheet2.xml", &sheet_payload),
                ("xl/worksheets/sheet3.xml", &sheet_payload),
            ],
        );

        // 单个 sheet (~3100 B) 未超单条目上限 4096 B，但 3 个累计 (~9300 B) 超过整包上限 7000 B。
        assert!(
            extract_xlsx_with_limits(&xlsx_path, 4096, 7000).is_none(),
            "多工作表累计解压超出整包预算时必须返回 None"
        );
        assert!(
            extract_xlsx_with_limits(&xlsx_path, 4096, 12_000).is_some(),
            "累计体积在预算内时应正常抽出文本"
        );
    }

    #[test]
    fn lying_zip_header_uncompressed_size_is_still_caught_by_take_limit() {
        let dir = tempfile::tempdir().unwrap();
        let docx_path = dir.path().join("lying_header.docx");
        let xml = format!(
            "<w:document xmlns:w=\"urn:w\"><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>",
            "Z".repeat(4096)
        );
        write_zip(&docx_path, &[("word/document.xml", &xml)]);

        // 篡改本地文件头（PK\x03\x04 偏移 22..26）与中央目录头（PK\x01\x02 偏移 24..28）
        // 的未压缩大小字段，伪装成只有 32 字节，验证 `take(limit + 1)` 依然能拦住真实膨胀流。
        let mut raw = fs::read(&docx_path).unwrap();
        let true_len = (xml.len() as u32).to_le_bytes();
        let fake_len = 32u32.to_le_bytes();
        let mut patched = 0usize;
        for idx in 0..raw.len().saturating_sub(4) {
            if raw[idx..idx + 4] == true_len {
                raw[idx..idx + 4].copy_from_slice(&fake_len);
                patched += 1;
            }
        }
        assert!(patched >= 2, "应篡改本地头与中央目录头中的未压缩大小");
        fs::write(&docx_path, &raw).unwrap();

        assert!(
            read_zip_entry_with_limit(&docx_path, "word/document.xml", 1024).is_none(),
            "即便 zip 头谎报未压缩大小，流式 take 上限也必须拦截超限解压"
        );
    }

    // --- 现代开发者扩展名、无扩展名构建文件与 .ipynb ---

    #[test]
    fn modern_dev_extensions_and_extensionless_files_extract_while_env_is_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let rules = IndexRules::default();

        let cases = [
            (
                "Widget.svelte",
                "<script>let count = 0;</script><p>svelte-token</p>",
            ),
            (
                "Page.astro",
                "---\nconst title = 'astro-token';\n---\n<h1>{title}</h1>",
            ),
            (
                "Dockerfile",
                "FROM rust:1.85-alpine\nRUN echo dockerfile-token",
            ),
            (
                "Makefile",
                "build:\n\tcargo build --release # makefile-token",
            ),
            (".gitignore", "target/\nnode_modules/\n# gitignore-token"),
            (".editorconfig", "root = true\n# editorconfig-token"),
        ];

        for (name, content) in cases {
            let path = dir.path().join(name);
            fs::write(&path, content).unwrap();
            assert!(
                is_extractable_with(&path, &rules),
                "{name} 应被识别为可抽取类型"
            );
            let extracted =
                extract_text_with(&path, &rules).unwrap_or_else(|| panic!("{name} 应能抽出文本"));
            assert!(extracted.contains(content.lines().last().unwrap()));
        }

        // 安全红线：.env / prod.env 默认绝不可进全文索引。
        for secret_file in [".env", "production.env"] {
            let env_path = dir.path().join(secret_file);
            fs::write(&env_path, "API_SECRET=top_secret_do_not_index").unwrap();
            assert!(
                !is_extractable_with(&env_path, &rules),
                "{secret_file} 默认不应算可抽取类型"
            );
            assert!(
                extract_text_with(&env_path, &rules).is_none(),
                "{secret_file} 默认不应被抽取"
            );
        }
    }

    #[test]
    fn ipynb_extracts_cell_sources_and_skips_outputs_base64_noise() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("analysis.ipynb");
        let notebook = serde_json::json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {
                "kernelspec": { "name": "python3", "display_name": "metadata_noise_kernel" }
            },
            "cells": [
                {
                    "cell_type": "markdown",
                    "metadata": {},
                    "source": "# 特征工程实验记录 ipynb_markdown_sentinel"
                },
                {
                    "cell_type": "code",
                    "execution_count": 1,
                    "metadata": {},
                    "source": [
                        "import pandas as pd\n",
                        "df = pd.read_csv('metrics.csv') # ipynb_code_array_sentinel"
                    ],
                    "outputs": [
                        {
                            "output_type": "display_data",
                            "data": {
                                "image/png": "iVBORw0KGgoAAAANSUhEUgAAAAUA_OUTPUT_BASE64_NOISE",
                                "text/plain": ["<Figure size 640x480_OUTPUT_TEXT_NOISE>"]
                            }
                        }
                    ]
                },
                {
                    "cell_type": "code",
                    "metadata": {},
                    "source": ["   ", "\n"],
                    "outputs": []
                }
            ]
        });
        fs::write(&path, serde_json::to_vec(&notebook).unwrap()).unwrap();

        let rules = IndexRules::default();
        assert!(is_extractable_with(&path, &rules));
        let text = extract_text_with(&path, &rules).expect(".ipynb 应抽出单元格源码");
        assert!(text.contains("ipynb_markdown_sentinel"));
        assert!(text.contains("ipynb_code_array_sentinel"));
        assert!(
            !text.contains("OUTPUT_BASE64_NOISE"),
            "outputs 中的 base64 数据绝不应混入抽取文本: {text}"
        );
        assert!(
            !text.contains("OUTPUT_TEXT_NOISE"),
            "outputs 块应被整体跳过: {text}"
        );
        assert!(
            !text.contains("metadata_noise_kernel"),
            "顶层 metadata 不应混入正文: {text}"
        );
    }

    // --- PDF 分页符（\x0C）与无文本层/空白 PDF 返回 None ---

    fn build_minimal_pdf(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        let mut offsets = Vec::with_capacity(objects.len());
        for (idx, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    fn pdf_stream_object(stream_body: &[u8]) -> Vec<u8> {
        let mut obj = format!("<< /Length {} >>\nstream\n", stream_body.len()).into_bytes();
        obj.extend_from_slice(stream_body);
        obj.extend_from_slice(b"\nendstream");
        obj
    }

    #[test]
    fn multi_page_pdf_preserves_form_feed_page_delimiters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two_pages.pdf");

        let p1_stream = b"BT /F1 18 Tf 72 700 Td (FirstPageAlphaToken) Tj ET";
        let p2_stream = b"BT /F1 18 Tf 72 700 Td (SecondPageBetaToken) Tj ET";
        let pdf_bytes = build_minimal_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            pdf_stream_object(p1_stream),
            pdf_stream_object(p2_stream),
        ]);
        fs::write(&path, pdf_bytes).unwrap();

        let extracted = extract_text(&path).expect("双页文本 PDF 应成功抽取");
        assert!(
            extracted.contains('\x0C'),
            "多页 PDF 抽取结果应保留 \\x0C 分页符: {extracted:?}"
        );
        let pages: Vec<&str> = extracted.split('\x0C').collect();
        assert_eq!(pages.len(), 2, "双页 PDF 按 \\x0C 切分后应恰好两段");
        assert!(pages[0].contains("FirstPageAlphaToken"));
        assert!(pages[1].contains("SecondPageBetaToken"));
    }

    #[test]
    fn whitespace_only_and_image_only_pdfs_return_none_from_extract_pdf() {
        let dir = tempfile::tempdir().unwrap();

        // 1) 仅含空白字符文本流的 PDF
        let blank_text_pdf = dir.path().join("whitespace_only.pdf");
        let blank_stream = b"BT /F1 18 Tf 72 700 Td (     ) Tj ET";
        let blank_bytes = build_minimal_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            pdf_stream_object(blank_stream),
        ]);
        fs::write(&blank_text_pdf, blank_bytes).unwrap();
        assert!(
            extract_text(&blank_text_pdf).is_none(),
            "仅含空白字符的 PDF 必须返回 None，不制造空文档索引噪音"
        );

        // 2) 纯图片 XObject 扫描件 PDF（无任何文本操作符）
        let scanned_pdf = dir.path().join("image_only.pdf");
        let rgb_2x2 = [255u8; 2 * 2 * 3];
        let mut img_obj = format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
            rgb_2x2.len()
        )
        .into_bytes();
        img_obj.extend_from_slice(&rgb_2x2);
        img_obj.extend_from_slice(b"\nendstream");

        let draw_img = b"q 200 0 0 200 50 500 cm /Im0 Do Q";
        let scanned_bytes = build_minimal_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            img_obj,
            pdf_stream_object(draw_img),
        ]);
        fs::write(&scanned_pdf, scanned_bytes).unwrap();
        assert!(
            extract_text(&scanned_pdf).is_none(),
            "无文本层的扫描件 PDF 必须返回 None 以触发后续离线 OCR 队列"
        );
    }
}
