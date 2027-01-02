use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
use tauri_plugin_opener::OpenerExt;

use crate::HotkeyState;
use crate::autohide::AutoHideSuppressor;
use crate::config::ConfigState;
use crate::file_icons::FileIconCache;
use crate::highlight::{TextSegment, highlight_name, segments_from_ranges};
use crate::indexing_status::{IndexingSnapshot, IndexingStatus};
use crate::logging;
use crate::perf::HotkeyPerfState;
use crate::rebuild::{
    IndexStatsDto, MigrateStorageResultDto, RebuildGuard, RemoveRootStatsDto, StorageInfoDto,
};
use crate::state::SearchState;
use crate::window_fx;

#[derive(Serialize)]
pub struct SearchHitDto {
    /// 打开文件、在资源管理器定位用这个原始值——canonicalize 出来的
    /// `\\?\` 前缀不能剥，剥了长路径场景会重新撞上 Win32 的 MAX_PATH 限制。
    pub path: String,
    /// 结果行、预览区渲染路径文本专用，`\\?\`/`\\?\UNC\` 前缀已经剥掉。
    /// 只用于展示，不要拿去做文件操作。
    pub display_path: String,
    /// 拆出来单独给前端渲染文件名那一行，省得前端再解析一遍路径。
    pub name: String,
    pub name_segments: Vec<TextSegment>,
    pub snippet_segments: Vec<TextSegment>,
    pub score: f32,
}

#[derive(Serialize)]
pub struct SearchPageDto {
    pub hits: Vec<SearchHitDto>,
    pub total: usize,
}

const MAX_PREVIEW_WINDOWS: usize = 24;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PreviewWindowDto {
    pub segments: Vec<TextSegment>,
    pub line: Option<usize>,
    pub page: Option<usize>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PreviewDto {
    pub segments: Vec<TextSegment>,
    pub windows: Vec<PreviewWindowDto>,
    pub match_count: usize,
}

#[derive(Serialize)]
pub struct IndexStatusDto {
    pub has_index: bool,
    pub num_docs: u64,
    /// 已注册的全部索引根，已经过 `dowse::display_path` 清洗（剥掉
    /// Windows 扩展长度路径的 `\\?\`/`\\?\UNC\` 前缀）——这是"给人看的路径
    /// 一律过 display_path"这条规矩在多根场景下唯一的出口，前端拿到手就是
    /// 可以直接渲染的文本，不用（也不应该）自己再处理一遍。空态浮窗据此列出
    /// 全部根（症状 5：选完目录之后要能看得见）。
    pub roots: Vec<String>,
}

fn file_name_of(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// 快捷键速查浮层（Ctrl+/）要显示"呼出"这一行实际绑定的全局快捷键，而不是
/// 硬编码默认值——`hotkey` 目前只能手改配置文件，真改过的话浮层不该继续
/// 显示旧的默认值。原样返回 `tauri-plugin-global-shortcut` 认的格式化字符串
/// （如 "Alt+Backquote"），人类可读的转换（Backquote -> `）交给前端做，
/// 跟其它 DTO 一样"Rust 只管传值，展示格式前端定"。
#[tauri::command]
pub fn get_hotkey(config: State<ConfigState>) -> String {
    config.get().hotkey
}

/// 前端打开浮窗/挂载时调用一次，用来决定空输入/无索引/有索引三种引导状态。
/// 根列表直接读索引的 meta（`dowse::registered_roots`），并通过 `SearchState::acquire`
/// 自动感知外部 CLI 首次建库或代际切换，顺带同步 `assetProtocol` 目录白名单。
#[tauri::command]
pub fn index_status(app: tauri::AppHandle, search: State<SearchState>) -> IndexStatusDto {
    let index_dir = crate::config::index_dir().ok();
    if let Some(dir) = index_dir.as_deref() {
        crate::rebuild::sync_asset_protocol_roots(&app, dir);
    }
    let searcher = index_dir.as_deref().and_then(|dir| search.acquire(dir));
    let roots: Vec<String> = index_dir
        .as_deref()
        .map(crate::rebuild::effective_or_recoverable_roots)
        .unwrap_or_default()
        .into_iter()
        .map(|p| dowse::display_path(&p.to_string_lossy()))
        .collect();
    let (has_index, num_docs) = match searcher.as_deref() {
        Some(s) if !roots.is_empty() => (true, s.num_docs()),
        _ => (false, 0),
    };
    IndexStatusDto {
        has_index,
        num_docs,
        roots,
    }
}

/// 建索引进度的当前快照——窗口每次呼出都应该拉一次这个，再接续事件流
/// （`dowse://rebuild-progress`/`dowse://ocr-progress`）：窗口隐藏期间事件照样
/// 会发，但前端没监听、没地方存，重新唤出时必须能补一次，不能是一片空白
/// 或者停在呼出前那一刻的旧快照。
#[tauri::command]
pub fn indexing_status(status: State<IndexingStatus>) -> IndexingSnapshot {
    status.snapshot()
}

/// 浮窗"类型/排序"两个幽灵态下拉的取值透传到这里，翻译成 dowse 的
/// 分组常量/`SortMode`——全程在 `spawn_blocking` 工作线程中以无锁 `Arc<Searcher>`
/// 并发执行，绝不阻塞主 UI STA 线程或其它并发查询。
#[tauri::command]
pub async fn search(
    app: tauri::AppHandle,
    query: String,
    limit: usize,
    offset: usize,
    ext_group: Option<String>,
    sort: Option<String>,
) -> Result<SearchPageDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(searcher) = app.state::<SearchState>().acquire_current() else {
            return Ok(SearchPageDto {
                hits: Vec::new(),
                total: 0,
            });
        };

        let group = dowse::ext_group_by_name(ext_group.as_deref());
        let sort_mode = dowse::SortMode::parse(sort.as_deref());

        let page = searcher
            .search_paged(&query, limit, offset, group, sort_mode)
            .map_err(|e| e.to_string())?;
        let hits = page
            .hits
            .into_iter()
            .map(|hit| {
                let name = file_name_of(&hit.path);
                let name_segments = highlight_name(&name, &query);
                let snippet_segments = segments_from_ranges(&hit.snippet, &hit.highlighted);
                SearchHitDto {
                    display_path: dowse::display_path(&hit.path),
                    path: hit.path,
                    name,
                    name_segments,
                    snippet_segments,
                    score: hit.score,
                }
            })
            .collect();
        Ok(SearchPageDto {
            hits,
            total: page.total,
        })
    })
    .await
    .map_err(|err| format!("搜索后台任务异常: {err}"))?
}

/// 结果列表选中一行后，取更长的命中上下文（支持同文件多处命中窗口与行号/页码定位）给预览区。
/// 通过 `Arc<Searcher>` 释放 `Mutex` 后在 `spawn_blocking` 独立执行，大文件 Jieba 分词不再阻塞并发 `search` 与托盘菜单。
#[tauri::command]
pub async fn preview(
    app: tauri::AppHandle,
    path: String,
    query: String,
) -> Result<Option<PreviewDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(searcher) = app.state::<SearchState>().acquire_current() else {
            return Ok(None);
        };
        let Some(detail) = searcher
            .preview_windows(&path, &query, MAX_PREVIEW_WINDOWS)
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let windows: Vec<PreviewWindowDto> = detail
            .windows
            .into_iter()
            .map(|w| PreviewWindowDto {
                segments: segments_from_ranges(&w.snippet, &w.highlighted),
                line: w.line,
                page: w.page,
            })
            .collect();
        let segments = windows
            .first()
            .map(|w| w.segments.clone())
            .unwrap_or_default();
        Ok(Some(PreviewDto {
            segments,
            windows,
            match_count: detail.match_count,
        }))
    })
    .await
    .map_err(|err| format!("预览后台任务异常: {err}"))?
}

/// 根据当前配置解析活跃的行号跳转编辑器名称（`"VS Code"` / `"Antigravity IDE"` / `"Cursor"` / 自定义程序等）；
/// 设为 `"system"` 或未检测到/缺失时返回 `None`。
#[tauri::command]
pub async fn detect_line_editor(app: tauri::AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = app.state::<ConfigState>().get();
        Ok(crate::editor::resolve_active_editor(&cfg).map(|editor| editor.name))
    })
    .await
    .map_err(|err| format!("探测编辑器任务异常: {err}"))?
}

/// 校验所有打开/定位命令传入的本地文件路径：
/// - 拒绝空串、控制字符与相对路径（强制 `Path::new(path).is_absolute()`，阻断 `-` 命令行选项注入与 `http:`/`ms-msdt:` 协议注入）；
/// - 要求磁盘上确为已存在的普通文件（`is_file()`）。
fn validate_local_file_target(raw: &str) -> Result<&Path, String> {
    if raw.is_empty() || raw.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return Err("目标文件路径无效".to_string());
    }
    if raw.trim_start().starts_with('-') {
        return Err("拒绝打开非法的相对或参数路径".to_string());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("仅允许打开本地绝对文件路径".to_string());
    }
    // 盘符被别的盘占用时，同一路径下可能碰巧有另一个文件，不能打开它。
    if let Ok(index_dir) = crate::config::index_dir()
        && let Some(message) = unavailable_message(dowse::path_availability(&index_dir, path), path)
    {
        return Err(message);
    }
    if !path.is_file() {
        return Err(crate::i18n::strings().file_missing_error.to_string());
    }
    Ok(path)
}

/// 文件打不开的原因，写给用户看；能打开时为 `None`。
fn unavailable_message(availability: dowse::PathAvailability, path: &Path) -> Option<String> {
    use dowse::PathAvailability as A;
    let strings = crate::i18n::strings();
    let drive = || drive_label(path);
    match availability {
        A::Available => None,
        A::DriveNotConnected => Some(strings.drive_not_connected_error.replace("{}", &drive())),
        A::DifferentDrive => Some(strings.different_drive_error.replace("{}", &drive())),
        A::Missing => Some(strings.file_missing_error.to_string()),
    }
}

/// `E:`；网络路径是 `\\server\share`。
fn drive_label(path: &Path) -> String {
    let clean = dowse::display_path(&path.to_string_lossy());
    match Path::new(&clean).components().next() {
        Some(std::path::Component::Prefix(prefix)) => {
            prefix.as_os_str().to_string_lossy().into_owned()
        }
        _ => clean,
    }
}

/// 判断目标路径是否命中可直接由 Windows Shell 解释执行的高危脚本/可执行文件扩展名集合
/// （同时剥除末尾句点/空格及 NTFS `:stream` 备用数据流后缀，严防 Win32 规范化绕过）。
pub fn is_dangerous_executable_ext(path: &Path) -> bool {
    let Some(raw_name) = path.file_name().map(|n| n.to_string_lossy()) else {
        return false;
    };
    let without_ads = match raw_name.split_once(':') {
        Some((base, _)) => base,
        None => raw_name.as_ref(),
    };
    let normalized_name = without_ads.trim_end_matches([' ', '.']);
    let Some(ext) = Path::new(normalized_name)
        .extension()
        .and_then(|e| e.to_str())
    else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "bat"
            | "cmd"
            | "ps1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "wsf"
            | "wsh"
            | "hta"
            | "scr"
            | "pif"
            | "com"
            | "exe"
            | "msi"
            | "msp"
            | "reg"
            | "lnk"
    )
}

#[derive(Debug, PartialEq, Eq)]
enum LineOpenPlan {
    EditorAtLine(usize),
    EditorPlainFile,
    FallbackSystemOpener,
    RejectDangerousWithoutEditor,
}

fn plan_open_file_at_line(dangerous: bool, has_editor: bool, line: Option<usize>) -> LineOpenPlan {
    let valid_line = line.filter(|&l| l > 0);
    if dangerous {
        return match (has_editor, valid_line) {
            (true, Some(l)) => LineOpenPlan::EditorAtLine(l),
            (true, None) => LineOpenPlan::EditorPlainFile,
            (false, _) => LineOpenPlan::RejectDangerousWithoutEditor,
        };
    }
    match (has_editor, valid_line) {
        (true, Some(l)) => LineOpenPlan::EditorAtLine(l),
        _ => LineOpenPlan::FallbackSystemOpener,
    }
}

/// 用配置选定的代码编辑器直达指定 1-based 行号；
/// 当目标属于高危脚本/可执行扩展名时，**严禁**回退到 `open_path` 直接运行脚本（无行号时以 `PlainFile`
/// 交给文本编辑器查看源码；无可用编辑器或启动报错时直接返回错误提示用户配置编辑器）。
#[tauri::command]
pub async fn open_file_at_line(
    app: tauri::AppHandle,
    path: String,
    line: Option<usize>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let target = validate_local_file_target(&path)?;
        let dangerous = is_dangerous_executable_ext(target);
        let cfg = app.state::<ConfigState>().get();
        let editor = crate::editor::resolve_active_editor(&cfg);

        match plan_open_file_at_line(dangerous, editor.is_some(), line) {
            LineOpenPlan::EditorAtLine(line_num) => {
                let ed = editor.expect("checked is_some");
                match ed.open_at_line(&path, line_num) {
                    Ok(()) => return Ok(()),
                    Err(err) if dangerous => {
                        return Err(format!(
                            "调用 {} 打开脚本第 {line_num} 行失败（已拦截系统默认执行）：{err}",
                            ed.name
                        ));
                    }
                    Err(err) => {
                        logging::log_warn(
                            "editor",
                            &format!(
                                "调用 {} 打开第 {line_num} 行失败，回退默认程序: {err}",
                                ed.name
                            ),
                        );
                    }
                }
            }
            LineOpenPlan::EditorPlainFile => {
                let ed = editor.expect("checked is_some");
                return ed.open_plain_file(&path).map_err(|err| {
                    format!("调用 {} 打开脚本失败（已拦截系统默认执行）：{err}", ed.name)
                });
            }
            LineOpenPlan::RejectDangerousWithoutEditor => {
                return Err(crate::i18n::strings()
                    .script_editor_required_error
                    .to_string());
            }
            LineOpenPlan::FallbackSystemOpener => {}
        }

        app.opener()
            .open_path(&path, None::<&str>)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|err| format!("打开文件任务异常: {err}"))?
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct DetectedEditorDto {
    pub id: String,
    pub name: String,
    pub binary: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct LineEditorSettingsDto {
    pub selected: String,
    pub custom_path: Option<String>,
    pub active_name: Option<String>,
    pub selected_missing: bool,
    pub detected: Vec<DetectedEditorDto>,
}

fn line_editor_dto_from_state(state: crate::editor::ResolvedEditorState) -> LineEditorSettingsDto {
    LineEditorSettingsDto {
        selected: state.selected,
        custom_path: state
            .custom_path
            .map(|p| dowse::display_path(&p.to_string_lossy())),
        active_name: state.active.map(|e| e.name),
        selected_missing: state.selected_missing,
        detected: state
            .detected
            .into_iter()
            .map(|ed| DetectedEditorDto {
                id: ed.id,
                name: ed.name,
                binary: dowse::display_path(&ed.binary.to_string_lossy()),
            })
            .collect(),
    }
}

/// 查询本机探测到的编辑器列表及当前行号跳转设置。
#[tauri::command]
pub async fn get_line_editor_settings(
    app: tauri::AppHandle,
) -> Result<LineEditorSettingsDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = app.state::<ConfigState>().get();
        Ok(line_editor_dto_from_state(
            crate::editor::resolve_editor_state(&cfg),
        ))
    })
    .await
    .map_err(|err| format!("读取编辑器配置任务异常: {err}"))?
}

/// 更新并持久化行号跳转编辑器选择；切换为 `"custom"` 时要求存在可用的自定义可执行文件。
#[tauri::command]
pub fn set_line_editor(
    config: State<ConfigState>,
    editor: String,
    custom_path: Option<String>,
) -> Result<LineEditorSettingsDto, String> {
    let editor = editor.trim().to_string();
    if !crate::editor::is_valid_editor_choice(&editor) {
        return Err(format!("不支持的编辑器选项：{editor}"));
    }
    let parsed_custom = custom_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if editor == "custom" {
        let effective = parsed_custom
            .as_ref()
            .cloned()
            .or_else(|| config.get().custom_line_editor_path);
        match effective {
            Some(path) if path.is_file() => {}
            Some(path) => {
                return Err(format!(
                    "所选编辑器程序不存在：{}",
                    dowse::display_path(&path.to_string_lossy())
                ));
            }
            None => return Err("请先选择要使用的编辑器程序".to_string()),
        }
    }
    crate::editor::invalidate_detected_editors_cache();
    config
        .set_line_editor(editor, parsed_custom)
        .map_err(|e| e.to_string())?;
    let updated = config.get();
    Ok(line_editor_dto_from_state(
        crate::editor::resolve_editor_state(&updated),
    ))
}

/// 按扩展名取系统关联图标（PNG base64 data URI），取不到返回 `None`。
#[tauri::command]
pub fn file_icon(cache: State<FileIconCache>, ext: String) -> Option<String> {
    cache.get(&ext)
}

#[cfg(target_os = "windows")]
fn confirm_dangerous_file_execution(app: &tauri::AppHandle, raw_path: &str) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_TOPMOST, MB_YESNO, MessageBoxW,
    };
    use windows::core::PCWSTR;

    let suppressor = app.state::<AutoHideSuppressor>();
    let _guard = suppressor.suppress_for_menu();
    let owner = app
        .get_webview_window("main")
        .and_then(|w| w.hwnd().ok())
        .map(|h| HWND(h.0));

    let s = crate::i18n::strings();
    let clean = dowse::display_path(raw_path);
    let body = format!("{}{clean}{}", s.exec_warn_prefix, s.exec_warn_suffix);
    let title_wide: Vec<u16> = s
        .exec_warn_title
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let body_wide: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();

    let res = unsafe {
        MessageBoxW(
            owner,
            PCWSTR(body_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2 | MB_TOPMOST,
        )
    };
    res == IDYES
}

#[cfg(not(target_os = "windows"))]
fn confirm_dangerous_file_execution(_app: &tauri::AppHandle, _raw_path: &str) -> bool {
    false
}

/// 用系统默认程序打开文件；若目标属于高危脚本或可执行文件，先弹出默认焦点在「否」的原生确认框，
/// 挂起 `AutoHideSuppressor` 防止失焦隐藏，仅在用户明确点击「是」后才允许执行。
#[tauri::command]
pub async fn open_file(app: tauri::AppHandle, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let target = validate_local_file_target(&path)?;
        if is_dangerous_executable_ext(target) && !confirm_dangerous_file_execution(&app, &path) {
            return Ok(());
        }
        app.opener()
            .open_path(&path, None::<&str>)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|err| format!("打开文件任务异常: {err}"))?
}

/// 在文件资源管理器里定位并选中该文件：先剥离 `\\?\` / `\\?\UNC\` Verbatim 前缀，
/// 再优先调用 `app.opener().reveal_item_in_dir`（避免 `explorer /select,"\\?\..."` 触发 `E_INVALIDARG`）。
#[tauri::command]
pub async fn reveal_in_folder(app: tauri::AppHandle, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _ = validate_local_file_target(&path)?;
        let clean = dowse::display_path(&path);
        if let Err(err) = app.opener().reveal_item_in_dir(Path::new(&clean)) {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                use std::process::Stdio;
                if !clean.contains('"') {
                    let arg = format!("/select,\"{clean}\"");
                    return std::process::Command::new("explorer")
                        .raw_arg(arg)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| e.to_string());
                }
            }
            return Err(err.to_string());
        }
        Ok(())
    })
    .await
    .map_err(|err| format!("定位文件夹任务异常: {err}"))?
}

/// 全量重建索引。目标目录来自前端的目录选择器（或托盘"重建索引"/"更改索引
/// 文件夹…"复用/新选的目录）。实际工作全部在 `rebuild::perform_rebuild`
/// 里——浮窗按钮、托盘两个菜单项三个入口共用同一份实现，行为保证一致。
///
/// 建索引期间通过 `dowse://rebuild-progress` 事件把进度实时推给前端（浮窗的
/// "实时直播"效果），频率由 dowse 的 `PROGRESS_INTERVAL` 控制。
/// `RebuildGuard` 防止这个命令和托盘的重建入口并发触发——已经有一次在跑
/// 就直接报错，不会互相踩踏。
#[tauri::command]
pub async fn rebuild_index(
    app: tauri::AppHandle,
    dir: String,
    respect_gitignore: Option<bool>,
    ocr_enabled: Option<bool>,
    media_text_enabled: Option<bool>,
) -> Result<IndexStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    let root_opts = dowse::RootOptions {
        respect_gitignore,
        ocr_enabled,
        media_text_enabled,
    };
    guard
        .run(move || {
            let target = PathBuf::from(&dir)
                .canonicalize()
                .map_err(|_| "目录不存在".to_string())?;
            let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
            crate::rebuild::ensure_rebuild_target_allowed(&index_dir, &target)?;
            crate::rebuild::perform_rebuild_with_options(&app, target, root_opts)
        })
        .await
}

/// 添加一个索引根（多根索引，里程碑 7）。浮窗空态"添加文件夹"链接走这个
/// 命令——跟 `rebuild_index` 是姊妹命令：都由 `rebuild::perform_*` 实现、
/// 都用 `RebuildGuard` 防并发、都靠 `dowse://rebuild-progress` 事件直播进度，
/// 唯一区别是这个不动现有索引内容，只对新根做一次目录树 upsert。
#[tauri::command]
pub async fn add_root(
    app: tauri::AppHandle,
    dir: String,
    respect_gitignore: Option<bool>,
    ocr_enabled: Option<bool>,
    media_text_enabled: Option<bool>,
) -> Result<IndexStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    let root_opts = dowse::RootOptions {
        respect_gitignore,
        ocr_enabled,
        media_text_enabled,
    };
    let root_opts = (!root_opts.is_default()).then_some(root_opts);
    guard
        .run(move || {
            crate::rebuild::perform_add_or_bootstrap_with_options(
                &app,
                PathBuf::from(dir),
                root_opts,
            )
        })
        .await
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct InspectDirBucketDto {
    pub name: String,
    pub files: usize,
    pub images: usize,
    pub bytes: u64,
}

#[derive(Serialize, Clone)]
pub struct InspectFolderDto {
    pub path: String,
    pub drive_kind: String,
    pub effective_respect_gitignore: bool,
    pub effective_ocr_enabled: bool,
    pub text_files: usize,
    pub head_only_text_files: usize,
    pub doc_files: usize,
    pub image_files: usize,
    pub media_files: usize,
    pub total_indexable_files: usize,
    pub total_source_bytes: u64,
    pub skipped_total: usize,
    pub skipped_secret: usize,
    pub skipped_oversize: usize,
    pub skipped_ocr_disabled: usize,
    pub estimated_index_bytes: u64,
    pub estimated_text_seconds: u64,
    pub estimated_ocr_seconds: u64,
    pub scan_ms: u64,
    pub top_dirs_by_files: Vec<InspectDirBucketDto>,
    pub top_dirs_by_images: Vec<InspectDirBucketDto>,
    pub already_indexed: bool,
    pub nesting_conflict: Option<String>,
    pub advisories: Vec<String>,
    pub storage: StorageInfoDto,
}

fn is_bare_drive_root_str(clean_path: &str) -> bool {
    let trimmed = clean_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.chars().all(|c| c == '/') {
        return true;
    }
    let norm = trimmed.replace('/', "\\");
    let bytes = norm.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2..].iter().all(|&b| b == b'\\')
}

#[allow(clippy::too_many_arguments)]
fn classify_inspect_advisories(
    clean_path: &str,
    drive_kind: &str,
    home_dir: Option<&Path>,
    target: &Path,
    effective_ocr_enabled: bool,
    image_files: usize,
    estimated_index_bytes: u64,
    available_disk_bytes: Option<u64>,
) -> Vec<String> {
    let mut advisories = Vec::new();
    if is_bare_drive_root_str(clean_path) {
        advisories.push("drive_root".to_string());
    }
    if home_dir.is_some_and(|h| dowse::same_root_path(h, target)) {
        advisories.push("user_profile_root".to_string());
    }
    let lower = clean_path.replace('/', "\\").to_ascii_lowercase();
    let is_appdata = lower.split('\\').any(|seg| seg == "appdata");
    let is_sys_dir = lower.starts_with(r"c:\windows")
        || lower == r"c:\program files"
        || lower.starts_with(r"c:\program files\")
        || lower == r"c:\program files (x86)"
        || lower.starts_with(r"c:\program files (x86)\");
    if is_appdata || is_sys_dir {
        advisories.push("system_or_appdata".to_string());
    }
    if drive_kind == "network" {
        advisories.push("network_drive".to_string());
    }
    if effective_ocr_enabled && image_files >= 500 {
        advisories.push("large_ocr_queue".to_string());
    }
    if estimated_index_bytes >= 500 * 1024 * 1024 {
        advisories.push("large_index_footprint".to_string());
    }
    let min_needed = estimated_index_bytes
        .saturating_mul(2)
        .max(512 * 1024 * 1024);
    if available_disk_bytes.is_some_and(|avail| avail < min_needed) {
        advisories.push("low_disk_space".to_string());
    }
    advisories
}

fn map_dir_buckets(buckets: Vec<dowse::DirBucketStat>, root: &Path) -> Vec<InspectDirBucketDto> {
    buckets
        .into_iter()
        .map(|b| {
            let name = if dowse::same_root_path(&b.path, root) {
                root.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dowse::display_path(&b.path.to_string_lossy()))
            } else {
                b.path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dowse::display_path(&b.path.to_string_lossy()))
            };
            InspectDirBucketDto {
                name,
                files: b.files,
                images: b.images,
                bytes: b.bytes,
            }
        })
        .collect()
}

/// 建库/加根前的纯元数据干跑预检：返回分类文件数、阶段 1/2 预估耗时、预估索引占用、
/// 主要子目录贡献、风险提示与当前索引存储位置剩余空间（零正文读取、零 OCR）。
#[tauri::command]
pub async fn inspect_folder(
    app: tauri::AppHandle,
    dir: String,
    respect_gitignore: Option<bool>,
    ocr_enabled: Option<bool>,
) -> Result<InspectFolderDto, String> {
    let app_clone = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let target = PathBuf::from(&dir)
            .canonicalize()
            .map_err(|_| "目录不存在".to_string())?;
        if !target.is_dir() {
            return Err("所选路径不是有效文件夹".to_string());
        }
        let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
        let rules = dowse::load_rules(&index_dir);
        let opts = dowse::InspectOptions {
            respect_gitignore,
            ocr_enabled,
            top_n: 3,
        };
        let report = dowse::inspect_dir(&target, &rules, &opts).map_err(|e| e.to_string())?;
        let storage = crate::rebuild::build_storage_info(&app_clone)?;
        let existing = dowse::registered_roots(&index_dir).unwrap_or_default();
        let already_indexed = existing.iter().any(|r| dowse::same_root_path(r, &target));
        let nesting_conflict = if !already_indexed && !existing.is_empty() {
            dowse::assert_no_root_nesting(&existing, &target)
                .err()
                .map(|e| e.to_string())
        } else {
            None
        };
        let clean_path = dowse::display_path(&report.target_dir.to_string_lossy());
        let user_dirs = directories::UserDirs::new();
        let advisories = classify_inspect_advisories(
            &clean_path,
            &report.drive_kind,
            user_dirs.as_ref().map(|u| u.home_dir()),
            &target,
            report.effective_ocr_enabled,
            report.image_files,
            report.estimated_index_bytes,
            storage.available_disk_bytes,
        );
        let total_indexable_files = report
            .text_files
            .saturating_add(report.head_only_text_files)
            .saturating_add(report.doc_files)
            .saturating_add(report.image_files)
            .saturating_add(report.media_files);
        let total_source_bytes = report
            .text_bytes
            .saturating_add(report.head_only_text_bytes)
            .saturating_add(report.doc_bytes)
            .saturating_add(report.image_bytes);
        let skipped_total = report
            .skipped_excluded_dirs
            .saturating_add(report.skipped_ignored_dirs)
            .saturating_add(report.skipped_ignored_files)
            .saturating_add(report.skipped_excluded_ext)
            .saturating_add(report.skipped_secret)
            .saturating_add(report.skipped_cloud)
            .saturating_add(report.skipped_oversize)
            .saturating_add(report.skipped_ocr_disabled)
            .saturating_add(report.skipped_unsupported);

        Ok(InspectFolderDto {
            path: clean_path,
            drive_kind: report.drive_kind,
            effective_respect_gitignore: report.effective_respect_gitignore,
            effective_ocr_enabled: report.effective_ocr_enabled,
            text_files: report.text_files,
            head_only_text_files: report.head_only_text_files,
            doc_files: report.doc_files,
            image_files: report.image_files,
            media_files: report.media_files,
            total_indexable_files,
            total_source_bytes,
            skipped_total,
            skipped_secret: report.skipped_secret,
            skipped_oversize: report.skipped_oversize,
            skipped_ocr_disabled: report.skipped_ocr_disabled,
            estimated_index_bytes: report.estimated_index_bytes,
            estimated_text_seconds: report.estimated_text_seconds,
            estimated_ocr_seconds: report.estimated_ocr_seconds,
            scan_ms: report.scan_ms,
            top_dirs_by_files: map_dir_buckets(report.top_dirs_by_files, &report.target_dir),
            top_dirs_by_images: map_dir_buckets(report.top_dirs_by_images, &report.target_dir),
            already_indexed,
            nesting_conflict,
            advisories,
            storage,
        })
    })
    .await
    .map_err(|err| format!("目录预检任务异常: {err}"))?
}

/// 图钉固定开关：前端点了图钉按钮就调这个命令，同时同步运行时抑制计数器与
/// `config.json` 持久化状态，重启应用后维持用户的常驻偏好（Issue #41）。
#[tauri::command]
pub fn set_pinned(
    suppressor: State<AutoHideSuppressor>,
    config: State<ConfigState>,
    pinned: bool,
) -> Result<(), String> {
    suppressor.set_pinned(pinned);
    config.set_pinned(pinned).map_err(|e| e.to_string())
}

/// 索引规则面板的读取入口：取当前索引目录旁 rules.json 里的规则（没配过就
/// 是逐字节等于老硬编码行为的默认值，见 `dowse::rules` 模块文档）。面板
/// Ctrl+, 打开时调一次拿表单初值。索引目录跟 `rebuild_index`/`add_root`
/// 用的是同一个（`crate::config::index_dir()`，固定在
/// `%LOCALAPPDATA%\dowse\index`），不需要额外传参区分。
#[tauri::command]
pub fn get_rules() -> Result<dowse::IndexRules, String> {
    let dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    Ok(dowse::load_rules(&dir))
}

/// 索引规则面板的保存入口。`max_file_mb` 兜底至少 1——0 或负数（前端数字
/// 输入框理论上传不出负数，但 0 是合法的用户输入）会让所有文件都判定超限
/// 跳过，没有意义。列表项的 trim/去空/大小写/去重统一交给
/// `IndexRules::normalize`，跟 CLI `dowse rules set` 落盘前那一步是同一份
/// 逻辑，两个入口保存出来的规则文件形态一致。
///
/// 只落盘规则文件，不在这里顺带触发重建——规则改了但索引没重建之前，
/// 新规则不会立刻生效（见 `dowse::rules` 模块文档"改规则后需重建索引才
/// 完全生效"），要不要立刻重建交给用户在面板上点"立即重建"决定。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_rules(
    exclude_dirs: Vec<String>,
    exclude_exts: Option<Vec<String>>,
    extra_text_exts: Vec<String>,
    max_file_mb: u64,
    max_text_file_mb: Option<u64>,
    skip_cloud_placeholders: Option<bool>,
    respect_gitignore: Option<bool>,
    save_every_min: Option<u64>,
    read_threads: Option<u64>,
) -> Result<dowse::IndexRules, String> {
    let dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    let existing = dowse::load_rules(&dir);
    let mut rules = dowse::IndexRules {
        exclude_dirs,
        exclude_exts: exclude_exts.unwrap_or(existing.exclude_exts),
        ignore_patterns: existing.ignore_patterns,
        extra_text_exts,
        max_file_mb: max_file_mb.max(1),
        max_text_file_mb,
        head_only_text_kb: existing.head_only_text_kb,
        skip_cloud_placeholders: skip_cloud_placeholders
            .unwrap_or(existing.skip_cloud_placeholders),
        respect_gitignore: respect_gitignore.unwrap_or(existing.respect_gitignore),
        save_every_min: save_every_min.unwrap_or(existing.save_every_min),
        read_threads: read_threads.unwrap_or(existing.read_threads),
    };
    rules.normalize();
    dowse::save_rules(&dir, &rules).map_err(|e| e.to_string())?;
    dowse::reload_active_rules(&dir);
    Ok(rules)
}

/// 设置面板通用区一次拉齐的初值。刻意不直接返回 `AppConfig`：一是不想把
/// `target_dir` 这类跟设置面板无关的内部字段泄漏给前端；二是"开机自启"要的
/// 是自启插件报告的**真实系统态**（`autolaunch().is_enabled()`），而 config
/// 里只存了"用户是否主动关过"（`autostart_user_disabled`）这个语义不同的位，
/// 不能拿来直接当勾选态用。
#[derive(Serialize)]
pub struct SettingsDto {
    pub hotkey: String,
    /// 当前键盘布局下各键位的键帽字符，供前端把 `hotkey` 显示成用户看到的样子。
    pub key_labels: std::collections::HashMap<String, String>,
    pub autostart_enabled: bool,
    pub lang: String,
    pub theme: String,
    pub ui_scale: f64,
    pub pinned: bool,
    pub window_position: Option<(i32, i32)>,
}

/// 设置面板打开时拉一次通用区的全部初值（改键/自启/语言/主题/缩放/图钉/窗口位置）。
/// 在 `spawn_blocking` 工作线程中刷新开机自启真实系统状态并同步托盘缓存，杜绝阻塞主 UI STA 线程。
#[tauri::command]
pub async fn get_config(app: tauri::AppHandle) -> Result<SettingsDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = app.state::<ConfigState>().get();
        let autostart_enabled = crate::msix::refresh_autostart_cache(&app);
        Ok(SettingsDto {
            hotkey: cfg.hotkey,
            key_labels: crate::hotkey::key_labels(),
            autostart_enabled,
            lang: cfg.lang,
            theme: cfg.theme,
            ui_scale: crate::config::normalize_ui_scale(cfg.ui_scale),
            pinned: cfg.pinned,
            window_position: cfg.window_position,
        })
    })
    .await
    .map_err(|err| format!("读取设置任务异常: {err}"))?
}

/// 设置面板"改键"：把新的组合键（`tauri-plugin-global-shortcut` 认的格式，
/// 如 "Ctrl+Alt+KeyK"）注册为全局呼出快捷键，并即时生效。
///
/// 流程严格按"先退旧、再注册新、失败回滚"来（任务书要求）：先 `unregister`
/// 旧键，再 `register` 新键；新键注册失败（最常见是被别的程序占用）就把旧键
/// **重新注册回去**、返回错误文案，绝不把用户留在"旧的退了、新的没上、两头
/// 空"的状态。注册成功才更新内存里的当前呼出键（`HotkeyState`——全局快捷键
/// 回调据它判断收到的是不是我们这个键；改键后启动时 move 进回调的旧常量会
/// 失配，所以必须用一份可更新的共享态）并落盘。
///
/// 内存态先于落盘更新：万一落盘失败（磁盘异常等极端情况），至少运行时是
/// 自洽的——新键已注册、回调也认它，只是这次没持久化，重启会回到旧键，
/// 错误文案里说清楚。
#[tauri::command]
pub fn set_hotkey(app: tauri::AppHandle, hotkey: String) -> Result<(), String> {
    let strings = crate::i18n::strings();
    let new_sc: Shortcut = hotkey
        .parse()
        .map_err(|e| format!("{}{e}", strings.hotkey_invalid_error))?;
    let new_sc = crate::hotkey::resolve(new_sc).ok_or(strings.hotkey_layout_error)?;
    let state = app.state::<HotkeyState>();
    let old_sc = *state.0.lock().expect("hotkey mutex poisoned");
    // 没变化直接成功：避免"退了再注册同一个键"的无谓抖动，也兜住前端重复提交。
    // 但启动时没抢到的键不算"没变化"，要真的再注册一次，别谎报成功。
    let gs = app.global_shortcut();
    if new_sc == old_sc && gs.is_registered(new_sc) {
        return Ok(());
    }

    // 先退旧键。旧键当初可能压根没注册上（比如启动时就被占用），unregister
    // 报错无所谓，忽略。
    let _ = gs.unregister(old_sc);
    match gs.register(new_sc) {
        Ok(()) => {
            *state.0.lock().expect("hotkey mutex poisoned") = new_sc;
            app.state::<ConfigState>()
                .set_hotkey(hotkey)
                .map_err(|e| format!("{}{e}", strings.hotkey_not_saved_error))?;
            Ok(())
        }
        Err(err) => {
            // 回滚：新键没抢到，把旧键重新注册回去，维持改键前的可用状态。
            let _ = gs.register(old_sc);
            Err(format!("{}{err}", strings.hotkey_taken_error))
        }
    }
}

/// 设置面板"开机自启"：在 `spawn_blocking` 工作线程中复用托盘同一条实现（`tray::apply_autostart`），
/// 杜绝在主 UI STA 线程同步等待 WinRT `StartupTask` 或注册表写入。
#[tauri::command]
pub async fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::tray::apply_autostart(&app, enabled))
        .await
        .map_err(|err| format!("切换开机自启任务异常: {err}"))?
}

/// 设置面板"界面语言"：只落盘，不做运行时热切换（见 `config.rs` 的 `lang`
/// 字段说明与前端 `i18n.ts`）。只认 auto/zh/en 三种取值，多一道防御防止脏值
/// 落盘让下次启动的语言解析出意外。
#[tauri::command]
pub fn set_lang(config: State<ConfigState>, lang: String) -> Result<(), String> {
    if !matches!(lang.as_str(), "auto" | "zh" | "en") {
        return Err(format!("不支持的语言取值：{lang}"));
    }
    config.set_lang(lang).map_err(|e| e.to_string())
}

/// 设置面板"外观主题"：即时同步窗口深浅色属性并持久化（auto / light / dark）。
#[tauri::command]
pub fn set_theme(
    window: tauri::WebviewWindow,
    config: State<ConfigState>,
    theme: String,
) -> Result<(), String> {
    if !matches!(theme.as_str(), "auto" | "light" | "dark") {
        return Err(format!("不支持的主题取值：{theme}"));
    }
    window_fx::apply_window_theme(&window, &theme);
    config.set_theme(theme).map_err(|e| e.to_string())
}

/// 设置面板 / 快捷键"界面缩放"：即时通过 WebView 原生 `set_zoom` 生效并持久化到 config.json。
#[tauri::command]
pub fn set_ui_scale(
    window: tauri::WebviewWindow,
    config: State<ConfigState>,
    scale: f64,
) -> Result<f64, String> {
    let normalized = crate::config::normalize_ui_scale(scale);
    window_fx::apply_ui_scale(&window, normalized);
    config.set_ui_scale(normalized).map_err(|e| e.to_string())
}

/// Esc 收起浮窗。前端原先直接调 JS 侧 `getCurrentWindow().hide()`，那是
/// Tauri core 插件的 `window|hide` 权限点，默认 capability（`core:default`）
/// 不包含它，真机上被 ACL 拒绝、Esc 按了没反应。这里改成走自定义命令，
/// 复用全局呼出快捷键同一条 `window_fx::hide_window` 路径——自定义命令不受
/// ACL 权限点约束，比在 capabilities 里放开 `core:window:allow-hide`
/// 权限面更小。
#[tauri::command]
pub fn hide_window(window: tauri::WebviewWindow) {
    window_fx::hide_window(&window);
}

/// 呼出延迟性能埋点的落地端：前端在窗口 `dowse://shown` 之后确认首帧真正
/// 绘制完成（双重 `requestAnimationFrame`，见 +page.svelte 的
/// `reportShownPerf`）才调这个命令。`HotkeyPerfState` 只在全局热键触发
/// "显示"这条路径上被标记过（见 lib.rs 的快捷键回调）——取不到值就说明
/// 这次显示不是热键触发的（比如托盘点击），静默跳过，不是错误。
#[tauri::command]
pub fn report_shown_perf(perf: State<HotkeyPerfState>) {
    let Some(started_at) = perf.take() else {
        return;
    };
    logging::log_line(
        "perf",
        &format!("呼出到可见 {}ms", started_at.elapsed().as_millis()),
    );
}

/// 击键到渲染性能埋点的落地端：前端搜索防抖(30ms)触发、拿到结果、Svelte
/// 完成 DOM 渲染后调一次（见 +page.svelte 的 `reportSearchPerf`）。
/// `e2e_ms` 是从触发搜索的输入事件到渲染完成的端到端耗时（含防抖等待），
/// `net_ms` 是从发起后端搜索调用到渲染完成的净耗时——README"击键到结果
/// 渲染"的语义更贴近端到端，但防抖窗口本身会把数字拉高一截，一并把
/// `debounce_ms` 打进日志，避免看日志的人把端到端数字误读成引擎有多慢。
/// 每次防抖触发记一条，不做采样聚合（日志按体积轮转，见 logging.rs）。
#[tauri::command]
pub fn report_search_perf(e2e_ms: f64, net_ms: f64, debounce_ms: u32) {
    logging::log_line(
        "perf",
        &format!(
            "击键到渲染 {}ms (端到端, 含防抖 {debounce_ms}ms) / 净 {}ms",
            e2e_ms.round() as i64,
            net_ms.round() as i64
        ),
    );
}

/// 查询当前索引存储位置、可用性、落盘体积明细与目标磁盘剩余空间（Issue #71）。
/// 在 `spawn_blocking` 后台线程统计目录体积，避免大索引 `WalkDir` 阻塞主 UI STA 线程。
#[tauri::command]
pub async fn get_storage_info(app: tauri::AppHandle) -> Result<StorageInfoDto, String> {
    tauri::async_runtime::spawn_blocking(move || crate::rebuild::build_storage_info(&app))
        .await
        .map_err(|err| format!("读取存储目录概况任务异常: {err}"))?
}

/// 将索引及元数据/规则/OCR 缓存安全迁移到新存储目录；`target_dir` 为 `None` 表示
/// 恢复默认目录。通过 `RebuildGuard` 串行化，避免与重建/加根并发踩踏。
#[tauri::command]
pub async fn migrate_storage(
    app: tauri::AppHandle,
    target_dir: Option<String>,
) -> Result<MigrateStorageResultDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    let parsed_target = target_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    guard
        .run(move || crate::rebuild::perform_migrate_storage(&app, parsed_target))
        .await
}

/// 在文件资源管理器中打开当前索引存储目录。
#[tauri::command]
pub fn open_storage_dir(app: tauri::AppHandle) -> Result<(), String> {
    let dir = crate::config::current_storage_dir().map_err(|e| e.to_string())?;
    if !dowse::is_storage_location_available(&dir) {
        return Err(format!("存储目录当前不可访问: {}", dir.display()));
    }
    if !dir.exists() {
        std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建存储目录: {e}"))?;
    }
    let explorer_dir = crate::msix::resolve_explorer_visible_dir(&dir);
    app.opener()
        .open_path(explorer_dir.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// 切换主窗口最大化/还原，返回切换后的最大化状态（Issue #64）。
#[tauri::command]
pub fn toggle_maximize(window: tauri::WebviewWindow) -> Result<bool, String> {
    window_fx::toggle_maximize(&window).map_err(|e| e.to_string())
}

/// 查询主窗口当前是否处于最大化状态。
#[tauri::command]
pub fn is_maximized(window: tauri::WebviewWindow) -> Result<bool, String> {
    window.is_maximized().map_err(|e| e.to_string())
}

/// 持久化当前普通态（非最大化）窗口的逻辑尺寸，供下次启动恢复。
#[tauri::command]
pub fn save_window_size(
    window: tauri::WebviewWindow,
    config: State<ConfigState>,
) -> Result<(), String> {
    if window.is_maximized().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
        return Ok(());
    }
    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
    let size = window.outer_size().map_err(|e| e.to_string())?;
    let logical_w = (size.width as f64 / scale).round() as u32;
    let logical_h = (size.height as f64 / scale).round() as u32;
    config
        .set_window_size(logical_w, logical_h)
        .map_err(|e| e.to_string())
}

/// 重置已保存的自定义窗口坐标并立即回到当前显示器居中偏上位置（Issue #41）。
#[tauri::command]
pub fn reset_window_position(window: tauri::WebviewWindow) -> Result<(), String> {
    window_fx::reset_window_position(&window)
}

// ── 多根索引目录管理（设置面板「索引与规则」） ──────────────────────────────────

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct IndexedRootDto {
    /// `meta.json` 里登记的原始路径，传回 `rebuild_single_root` / `remove_indexed_root` 使用。
    pub path: String,
    /// 剥除 `\\?\` 后的展示路径。
    pub display_path: String,
    /// 当前根下的已收录文档数（复用托盘同一套 `Searcher::count_under` 快速统计）。
    pub doc_count: u64,
    /// 该根目录实际生效的 `.gitignore` 开关。
    pub respect_gitignore: bool,
    /// 该根目录实际生效的离线 OCR 开关。
    pub ocr_enabled: bool,
    /// 是否读取该根目录下视频里的字幕和 MP3 的标签。
    pub media_text_enabled: bool,
}

/// 列出当前已注册的全部索引根目录及其各自文档计数与生效策略。
/// 尚未建过索引时返回空数组；元数据处于 `NeedsRebuild`（schema 升级或代际目录损坏）时
/// 自动恢复全部历史根目录及其策略覆盖（文档计数暂为 0），以便设置面板一键恢复重建。
#[tauri::command]
pub fn list_indexed_roots(app: tauri::AppHandle) -> Result<Vec<IndexedRootDto>, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    let rules = dowse::load_rules(&index_dir);
    let (roots, is_valid) =
        match dowse::inspect_index_meta(&index_dir).map_err(|e| e.to_string())? {
            dowse::IndexMetaState::Missing => (Vec::new(), false),
            dowse::IndexMetaState::NeedsRebuild => (
                dowse::recoverable_roots_from_meta(&index_dir)
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default(),
                false,
            ),
            dowse::IndexMetaState::Valid(roots) => (roots, true),
        };
    let searcher = (is_valid && !roots.is_empty())
        .then(|| app.state::<SearchState>().acquire(&index_dir))
        .flatten();
    Ok(roots
        .into_iter()
        .map(|root| {
            let raw = root.to_string_lossy().into_owned();
            let display_path = dowse::display_path(&raw);
            let doc_count = crate::tray::root_doc_count_with(searcher.as_deref(), &root);
            let opts =
                crate::rebuild::recover_root_options_for(&index_dir, &root).unwrap_or_default();
            IndexedRootDto {
                path: raw,
                display_path,
                doc_count,
                respect_gitignore: opts.effective_respect_gitignore(&rules),
                ocr_enabled: opts.effective_ocr_enabled(),
                media_text_enabled: opts.effective_media_text_enabled(),
            }
        })
        .collect())
}

/// 更新指定已注册根目录的 `.gitignore` / 离线 OCR / 媒体文字开关，并立即执行单根增量对账
/// （清理已关闭 OCR 的图片文档/排队项，或补入新启用的文件/图片）。
#[tauri::command]
pub async fn set_indexed_root_options(
    app: tauri::AppHandle,
    dir: String,
    respect_gitignore: Option<bool>,
    ocr_enabled: Option<bool>,
    media_text_enabled: Option<bool>,
) -> Result<IndexedRootDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    guard
        .run(move || {
            let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
            let root = crate::rebuild::resolve_registered_root(&index_dir, &dir)?;
            let rules = dowse::load_rules(&index_dir);
            let mut next_opts =
                dowse::root_options_for(&index_dir, &root).map_err(|e| e.to_string())?;
            if let Some(v) = respect_gitignore {
                next_opts.respect_gitignore = Some(v);
            }
            if let Some(v) = ocr_enabled {
                next_opts.ocr_enabled = Some(v);
            }
            if let Some(v) = media_text_enabled {
                next_opts.media_text_enabled = Some(v);
            }

            app.state::<crate::watcher::WatchController>().stop();
            crate::tray::set_busy(&app, true);
            crate::tray::refresh_tooltip(&app);

            if let Err(err) = dowse::set_root_options(&index_dir, &root, next_opts) {
                return crate::rebuild::fail_root_op(&app, &index_dir, err.to_string());
            }

            // 读视频可能要很久：交给重新挂上的监听在后台对账，有进度，也能随时退出。
            if media_text_enabled.is_none() {
                let mut updater = match dowse::IndexUpdater::open(&index_dir) {
                    Ok(u) => u,
                    Err(err) => {
                        return crate::rebuild::fail_root_op(&app, &index_dir, err.to_string());
                    }
                };
                if let Err(err) = dowse::reconcile(&root, &mut updater) {
                    drop(updater);
                    return crate::rebuild::fail_root_op(&app, &index_dir, err.to_string());
                }
            }

            let ocr_pending = dowse::OcrQueue::for_index_dir(&index_dir).pending_len();
            let new_searcher = match dowse::Searcher::open(&index_dir) {
                Ok(s) => s,
                Err(err) => return crate::rebuild::fail_root_op(&app, &index_dir, err.to_string()),
            };
            app.state::<SearchState>().replace(&index_dir, new_searcher);
            crate::rebuild::sync_asset_protocol_roots(&app, &index_dir);
            crate::rebuild::restart_watch_after_root_op(&app, &index_dir);
            app.state::<IndexingStatus>().begin_ocr(ocr_pending);
            crate::rebuild::emit_indexing_settled(&app);
            crate::tray::set_busy(&app, false);
            crate::tray::refresh_menu(&app);
            crate::tray::refresh_tooltip(&app);

            let raw = root.to_string_lossy().into_owned();
            let display_path = dowse::display_path(&raw);
            let doc_count = crate::tray::root_doc_count(&app, &root);
            Ok(IndexedRootDto {
                path: raw,
                display_path,
                doc_count,
                respect_gitignore: next_opts.effective_respect_gitignore(&rules),
                ocr_enabled: next_opts.effective_ocr_enabled(),
                media_text_enabled: next_opts.effective_media_text_enabled(),
            })
        })
        .await
}

/// 重建指定的单个索引根目录（不触碰其它兄弟根）。
#[tauri::command]
pub async fn rebuild_single_root(
    app: tauri::AppHandle,
    dir: String,
) -> Result<IndexStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    guard
        .run(move || {
            let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
            let root = crate::rebuild::resolve_registered_root(&index_dir, &dir)?;
            crate::rebuild::perform_rebuild_root(&app, root)
        })
        .await
}

/// 移除指定的单个索引根目录（删除该根名下文档与 OCR 队列项，保留其余根）。
#[tauri::command]
pub async fn remove_indexed_root(
    app: tauri::AppHandle,
    dir: String,
) -> Result<RemoveRootStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    guard
        .run(move || {
            let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
            let root = crate::rebuild::resolve_registered_root(&index_dir, &dir)?;
            crate::rebuild::perform_remove_root(&app, root)
        })
        .await
}

/// 重建当前全部已注册的索引根目录（1 个根走代际全量重建；2+ 个根在同一独占锁下逐根无损重建）。
#[tauri::command]
pub async fn rebuild_all_roots(app: tauri::AppHandle) -> Result<IndexStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    guard
        .run(move || crate::rebuild::perform_rebuild_all_roots(&app))
        .await
}

// ── 冷启动推荐目录（桌面 / 文档 / 下载） ─────────────────────────────────────────

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RecommendedDirDto {
    pub kind: String,
    pub path: String,
}

fn collect_recommended_dirs(candidates: &[(&str, Option<&Path>)]) -> Vec<RecommendedDirDto> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for &(kind, maybe_dir) in candidates {
        let Some(dir) = maybe_dir else {
            continue;
        };
        if !dir.is_dir() {
            continue;
        }
        if seen
            .iter()
            .any(|existing| dowse::same_root_path(existing, dir))
        {
            continue;
        }
        seen.push(dir.to_path_buf());
        out.push(RecommendedDirDto {
            kind: kind.to_string(),
            path: dowse::display_path(&dir.to_string_lossy()),
        });
    }
    out
}

/// 返回当前机器上真实存在的标准用户常用目录（桌面 / 文档 / 下载），供首次冷启动一键建索引。
#[tauri::command]
pub fn get_recommended_dirs() -> Vec<RecommendedDirDto> {
    let Some(user_dirs) = directories::UserDirs::new() else {
        return Vec::new();
    };
    collect_recommended_dirs(&[
        ("desktop", user_dirs.desktop_dir()),
        ("documents", user_dirs.document_dir()),
        ("downloads", user_dirs.download_dir()),
    ])
}

// ── AI / MCP 一键接入信息与外部白名单链接 ──────────────────────────────────────

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct McpInfoDto {
    pub version: String,
    pub binary_path: String,
    pub claude_code_command: String,
    pub mcp_json: String,
    pub codex_toml: String,
}

#[derive(Serialize)]
struct McpServersDoc<'a> {
    #[serde(rename = "mcpServers")]
    mcp_servers: McpDowseMap<'a>,
}

#[derive(Serialize)]
struct McpDowseMap<'a> {
    dowse: McpServerEntry<'a>,
}

#[derive(Serialize)]
struct McpServerEntry<'a> {
    command: &'a str,
    args: [&'a str; 1],
}

fn resolve_cli_binary_near(exe_path: Option<&Path>) -> String {
    if let Some(parent) = exe_path.and_then(|p| p.parent()) {
        for name in ["dowse.exe", "dowse-x86_64-pc-windows-msvc.exe", "dowse"] {
            let candidate = parent.join(name);
            if candidate.is_file() {
                return dowse::display_path(&candidate.to_string_lossy());
            }
        }
    }
    "dowse".to_string()
}

fn escape_toml_basic_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn build_mcp_info_for_binary(version: &str, binary_path: String) -> McpInfoDto {
    let claude_code_command = if binary_path == "dowse" {
        "claude mcp add --transport stdio dowse -- dowse mcp".to_string()
    } else {
        let escaped = binary_path.replace('"', "\\\"");
        format!("claude mcp add --transport stdio dowse -- \"{escaped}\" mcp")
    };
    let doc = McpServersDoc {
        mcp_servers: McpDowseMap {
            dowse: McpServerEntry {
                command: &binary_path,
                args: ["mcp"],
            },
        },
    };
    let mcp_json = serde_json::to_string_pretty(&doc).unwrap_or_else(|_| {
        "{\"mcpServers\":{\"dowse\":{\"command\":\"dowse\",\"args\":[\"mcp\"]}}}".to_string()
    });
    let escaped_toml = escape_toml_basic_string(&binary_path);
    let codex_toml = format!("[mcp_servers.dowse]\ncommand = \"{escaped_toml}\"\nargs = [\"mcp\"]");
    McpInfoDto {
        version: version.to_string(),
        binary_path,
        claude_code_command,
        mcp_json,
        codex_toml,
    }
}

/// 返回当前应用版本号、`dowse` CLI 可执行文件路径，以及可直接复制的 Claude Code /
/// Antigravity / Claude Desktop / Codex CLI MCP 接入配置。
#[tauri::command]
pub fn get_mcp_info() -> McpInfoDto {
    let binary_path = if crate::msix::is_packaged() {
        let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        crate::msix::resolve_packaged_cli_command(local_app_data.as_deref())
    } else {
        let exe = std::env::current_exe().ok();
        resolve_cli_binary_near(exe.as_deref())
    };
    build_mcp_info_for_binary(env!("CARGO_PKG_VERSION"), binary_path)
}

const ALLOWED_EXTERNAL_URL_BASES: [&str; 2] = [
    "https://github.com/ltspace/dowse",
    "https://lter.space/dowse",
];

fn validate_allowed_external_url(url: &str) -> Result<&str, String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("不允许打开该外部链接".to_string());
    }
    let allowed = ALLOWED_EXTERNAL_URL_BASES.iter().any(|base| {
        trimmed == *base
            || trimmed.strip_prefix(base).is_some_and(|rest| {
                rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
            })
    });
    if !allowed {
        return Err("链接不在允许的官方域名白名单内".to_string());
    }
    Ok(trimmed)
}

/// 仅允许打开 Dowse 官方 GitHub 仓库或文档站链接，杜绝暴露任意 URL/Shell 启动器。
#[tauri::command]
pub fn open_external_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let safe_url = validate_allowed_external_url(&url)?;
    app.opener()
        .open_url(safe_url, None::<&str>)
        .map_err(|e| e.to_string())
}

/// 读取持久化在 `config.json` 中的最近搜索历史（最新在前，最多 10 条）。
#[tauri::command]
pub fn get_search_history(config: State<ConfigState>) -> Vec<String> {
    crate::config::normalize_search_history(config.get().search_history)
}

/// 原子持久化最近搜索历史到 `config.json`，返回规范化后的最终列表。
#[tauri::command]
pub fn set_search_history(
    config: State<ConfigState>,
    entries: Vec<String>,
) -> Result<Vec<String>, String> {
    config
        .set_search_history(entries)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("dowse-cmd-test-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recommended_dirs_filters_nonexistent_and_deduplicates() {
        let tmp = TempDir::new("rec-dirs");
        let desktop = tmp.0.join("Desktop");
        let docs = tmp.0.join("Documents");
        let missing = tmp.0.join("DownloadsMissing");
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::create_dir_all(&docs).unwrap();

        let got = collect_recommended_dirs(&[
            ("desktop", Some(desktop.as_path())),
            ("documents", Some(docs.as_path())),
            ("downloads", Some(missing.as_path())),
            ("duplicate", Some(desktop.as_path())),
        ]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].kind, "desktop");
        assert_eq!(got[1].kind, "documents");
    }

    #[test]
    fn mcp_info_formats_fallback_and_resolved_sidecar_cleanly() {
        let fallback = build_mcp_info_for_binary("1.3.0", "dowse".to_string());
        assert_eq!(fallback.version, "1.3.0");
        assert_eq!(
            fallback.claude_code_command,
            "claude mcp add --transport stdio dowse -- dowse mcp"
        );
        let parsed: serde_json::Value = serde_json::from_str(&fallback.mcp_json).unwrap();
        assert_eq!(parsed["mcpServers"]["dowse"]["command"], "dowse");
        assert_eq!(parsed["mcpServers"]["dowse"]["args"][0], "mcp");
        assert_eq!(
            fallback.codex_toml,
            "[mcp_servers.dowse]\ncommand = \"dowse\"\nargs = [\"mcp\"]"
        );

        let tmp = TempDir::new("mcp-bin");
        let app_exe = tmp.0.join("dowse-app.exe");
        let cli_exe = tmp.0.join("dowse.exe");
        std::fs::write(&app_exe, b"").unwrap();
        std::fs::write(&cli_exe, b"").unwrap();
        let resolved = resolve_cli_binary_near(Some(&app_exe));
        assert!(resolved.ends_with("dowse.exe"));
        assert!(!resolved.starts_with(r"\\?\"));

        let spaced =
            build_mcp_info_for_binary("1.3.0", r"C:\Program Files\dowse\dowse.exe".to_string());
        assert_eq!(
            spaced.claude_code_command,
            r#"claude mcp add --transport stdio dowse -- "C:\Program Files\dowse\dowse.exe" mcp"#
        );
        let parsed_spaced: serde_json::Value = serde_json::from_str(&spaced.mcp_json).unwrap();
        assert_eq!(
            parsed_spaced["mcpServers"]["dowse"]["command"],
            r"C:\Program Files\dowse\dowse.exe"
        );
        assert_eq!(
            spaced.codex_toml,
            "[mcp_servers.dowse]\ncommand = \"C:\\\\Program Files\\\\dowse\\\\dowse.exe\"\nargs = [\"mcp\"]"
        );

        let quoted =
            build_mcp_info_for_binary("1.3.0", "C:\\Users\\dev\\\"custom\"\\dowse.exe".to_string());
        assert_eq!(
            quoted.codex_toml,
            "[mcp_servers.dowse]\ncommand = \"C:\\\\Users\\\\dev\\\\\\\"custom\\\"\\\\dowse.exe\"\nargs = [\"mcp\"]"
        );
    }

    #[test]
    fn external_url_allowlist_permits_official_and_rejects_lookalikes() {
        assert_eq!(
            validate_allowed_external_url("https://github.com/ltspace/dowse/releases/latest")
                .unwrap(),
            "https://github.com/ltspace/dowse/releases/latest"
        );
        assert_eq!(
            validate_allowed_external_url("https://github.com/ltspace/dowse").unwrap(),
            "https://github.com/ltspace/dowse"
        );
        assert_eq!(
            validate_allowed_external_url("https://lter.space/dowse/guide/").unwrap(),
            "https://lter.space/dowse/guide/"
        );

        for bad in [
            "",
            "https://github.com/ltspace/dowse-evil",
            "https://lter.space/dowse.evil.com/guide",
            "http://github.com/ltspace/dowse",
            "https://evil.example/https://github.com/ltspace/dowse",
            "file:///C:/Windows/System32/calc.exe",
            "https://github.com/ltspace/dowse/releases latest",
        ] {
            assert!(
                validate_allowed_external_url(bad).is_err(),
                "应当拒绝非白名单 URL: {bad}"
            );
        }
    }

    #[test]
    fn inspect_advisories_flags_risky_and_large_targets() {
        let home = Path::new(r"C:\Users\dev");
        let a_drive = classify_inspect_advisories(
            r"D:\",
            "fixed",
            Some(home),
            Path::new(r"D:\"),
            true,
            10,
            10 * 1024 * 1024,
            Some(100 * 1024 * 1024 * 1024),
        );
        assert!(a_drive.contains(&"drive_root".to_string()));
        assert!(!a_drive.contains(&"low_disk_space".to_string()));

        let a_docs = classify_inspect_advisories(
            r"C:\Users\dev\Documents",
            "fixed",
            Some(home),
            Path::new(r"C:\Users\dev\Documents"),
            true,
            17_070,
            600 * 1024 * 1024,
            Some(100 * 1024 * 1024),
        );
        assert!(a_docs.contains(&"large_ocr_queue".to_string()));
        assert!(a_docs.contains(&"large_index_footprint".to_string()));
        assert!(a_docs.contains(&"low_disk_space".to_string()));

        let a_profile = classify_inspect_advisories(
            r"C:\Users\dev",
            "fixed",
            Some(home),
            home,
            false,
            17_070,
            1024,
            Some(10 * 1024 * 1024 * 1024),
        );
        assert!(a_profile.contains(&"user_profile_root".to_string()));
        assert!(!a_profile.contains(&"large_ocr_queue".to_string()));

        let a_net = classify_inspect_advisories(
            r"E:\data",
            "network",
            Some(home),
            Path::new(r"E:\data"),
            true,
            0,
            1024,
            None,
        );
        assert!(a_net.contains(&"network_drive".to_string()));

        let a_appdata = classify_inspect_advisories(
            r"C:\Users\dev\AppData\Local",
            "fixed",
            Some(home),
            Path::new(r"C:\Users\dev\AppData\Local"),
            true,
            0,
            1024,
            None,
        );
        assert!(a_appdata.contains(&"system_or_appdata".to_string()));
    }

    #[test]
    fn validate_local_file_target_rejects_relative_protocol_and_directory_paths() {
        let tmp = TempDir::new("target-guard");
        let real_file = tmp.0.join("note.md");
        std::fs::write(&real_file, "ok").unwrap();

        assert!(validate_local_file_target(&real_file.to_string_lossy()).is_ok());
        for bad in [
            "",
            "relative\\note.md",
            "./note.md",
            "-n",
            "--evil-flag",
            "https://evil.example/payload.bat",
            "ms-msdt:/id PCWDiagnostic",
            &tmp.0.to_string_lossy(), // 目录而非文件
            &tmp.0.join("missing.md").to_string_lossy(),
        ] {
            assert!(
                validate_local_file_target(bad).is_err(),
                "must reject unsafe or non-file target: {bad}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_files_say_why() {
        use dowse::PathAvailability as A;
        let file = Path::new(r"\\?\E:\photos\a.jpg");
        assert_eq!(unavailable_message(A::Available, file), None);
        for availability in [A::DriveNotConnected, A::DifferentDrive] {
            let message = unavailable_message(availability, file).unwrap();
            assert!(
                message.contains("E:") && !message.contains("{}"),
                "{message}"
            );
            assert!(!message.contains(r"\\?\"), "{message}");
        }
        let missing = unavailable_message(A::Missing, file).unwrap();
        assert_eq!(missing, crate::i18n::strings().file_missing_error);
        assert_eq!(drive_label(Path::new(r"\\nas\media\a.jpg")), r"\\nas\media");
    }

    #[test]
    fn dangerous_executable_extensions_are_detected_including_trailing_dots_and_ads() {
        for ext in [
            "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "scr", "pif",
            "com", "exe", "msi", "msp", "reg", "lnk", "BAT", "Ps1",
        ] {
            let p = PathBuf::from(format!(r"C:\Temp\payload.{ext}"));
            assert!(
                is_dangerous_executable_ext(&p),
                "ext {ext} must be classified as dangerous"
            );
        }
        assert!(is_dangerous_executable_ext(Path::new(
            r"C:\Temp\payload.bat. "
        )));
        assert!(is_dangerous_executable_ext(Path::new(
            r"C:\Temp\payload.ps1::$DATA"
        )));

        for safe in ["md", "rs", "ts", "json", "txt", "pdf", "png", "docx"] {
            let p = PathBuf::from(format!(r"C:\Temp\doc.{safe}"));
            assert!(!is_dangerous_executable_ext(&p));
        }
    }

    #[test]
    fn open_file_at_line_never_falls_back_to_executing_dangerous_scripts() {
        // 高危脚本 + 有编辑器 + 有行号 -> 走编辑器行号跳转
        assert_eq!(
            plan_open_file_at_line(true, true, Some(42)),
            LineOpenPlan::EditorAtLine(42)
        );
        // 高危脚本 + 有编辑器 + 无行号 -> 走编辑器 PlainFile 打开源码，绝不走系统默认执行
        assert_eq!(
            plan_open_file_at_line(true, true, None),
            LineOpenPlan::EditorPlainFile
        );
        assert_eq!(
            plan_open_file_at_line(true, true, Some(0)),
            LineOpenPlan::EditorPlainFile
        );
        // 高危脚本 + 无编辑器 -> 直接拒绝并提示配置编辑器，绝不回退 open_path
        assert_eq!(
            plan_open_file_at_line(true, false, Some(10)),
            LineOpenPlan::RejectDangerousWithoutEditor
        );
        assert_eq!(
            plan_open_file_at_line(true, false, None),
            LineOpenPlan::RejectDangerousWithoutEditor
        );
        // 普通文档 + 无行号 -> 正常走系统关联程序
        assert_eq!(
            plan_open_file_at_line(false, true, None),
            LineOpenPlan::FallbackSystemOpener
        );
    }
}
