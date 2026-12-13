use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{Manager, State};
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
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
use crate::rebuild::{IndexStatsDto, MigrateStorageResultDto, RebuildGuard, StorageInfoDto};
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
/// 根列表直接读索引的 meta（`dowse::registered_roots`），不是走
/// `ConfigState::target_dir`——多根索引之后 meta 里的 roots 才是唯一可信的
/// 来源（`ConfigState::target_dir` 只在"从没建过索引"的引导流程里还有用）。
#[tauri::command]
pub fn index_status(search: State<SearchState>) -> IndexStatusDto {
    let guard = search.0.lock().expect("search state mutex poisoned");
    let (has_index, num_docs) = match guard.as_ref() {
        Some(s) => (true, s.num_docs()),
        None => (false, 0),
    };
    let roots = crate::config::index_dir()
        .ok()
        .and_then(|dir| dowse::registered_roots(&dir).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|p| dowse::display_path(&p.to_string_lossy()))
        .collect();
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
/// 分组常量/`SortMode`——语义（哪个字符串对应哪组扩展名、哪种排序）由
/// dowse 一处定义，Tauri 这层只是原样转发字符串，不在这里重复一份映射表。
/// `ext_group`/`sort` 都是可选参数：不传、传 "all"/未知字符串都表示不筛选/
/// 用默认相关性排序，前端传坏了也不会让搜索报错。
#[tauri::command]
pub fn search(
    search: State<SearchState>,
    query: String,
    limit: usize,
    offset: usize,
    ext_group: Option<String>,
    sort: Option<String>,
) -> Result<SearchPageDto, String> {
    let guard = search.0.lock().map_err(|_| "搜索状态异常".to_string())?;
    let Some(searcher) = guard.as_ref() else {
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
}

/// 结果列表选中一行后，取更长的命中上下文（支持同文件多处命中窗口与行号/页码定位）给预览区。
#[tauri::command]
pub fn preview(
    search: State<SearchState>,
    path: String,
    query: String,
) -> Result<Option<PreviewDto>, String> {
    let guard = search.0.lock().map_err(|_| "搜索状态异常".to_string())?;
    let Some(searcher) = guard.as_ref() else {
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
}

/// 探测本机是否安装了支持 `--goto file:line` 的代码编辑器（`"Cursor"` / `"VS Code"`）。
#[tauri::command]
pub fn detect_line_editor() -> Option<String> {
    crate::editor::detect_editor_name().map(str::to_string)
}

/// 用检测到的代码编辑器直达指定 1-based 行号；未传行号、未检测到编辑器或启动失败时，
/// 平滑回退到系统默认程序打开原文件。
#[tauri::command]
pub fn open_file_at_line(
    app: tauri::AppHandle,
    path: String,
    line: Option<usize>,
) -> Result<(), String> {
    if !Path::new(&path).exists() {
        return Err("目标路径不存在".to_string());
    }
    if let Some(line_num) = line.filter(|&l| l > 0)
        && let Some(editor) = crate::editor::detected_editor()
    {
        match editor.open_at_line(&path, line_num) {
            Ok(()) => return Ok(()),
            Err(err) => {
                logging::log_line(
                    "editor",
                    &format!("调用 {} --goto 打开失败，回退默认程序: {err}", editor.name),
                );
            }
        }
    }
    app.opener()
        .open_path(&path, None::<&str>)
        .map_err(|e| e.to_string())
}

/// 按扩展名取系统关联图标（PNG base64 data URI），取不到返回 `None`——前端据此
/// 回落到手绘的通用图标，不把"系统没有这个图标"当错误处理。`ext` 不带点，
/// 空字符串代表无扩展名文件。结果按扩展名缓存在 `FileIconCache` 里，
/// 一屏结果里一堆同后缀的文件只问系统一次。
#[tauri::command]
pub fn file_icon(cache: State<FileIconCache>, ext: String) -> Option<String> {
    cache.get(&ext)
}

/// 用系统默认程序打开文件。
#[tauri::command]
pub fn open_file(app: tauri::AppHandle, path: String) -> Result<(), String> {
    app.opener()
        .open_path(&path, None::<&str>)
        .map_err(|e| e.to_string())
}

/// 在文件资源管理器里定位并选中该文件——`explorer /select,"path"`。
/// 用 raw_arg 拼命令行而不是 .arg()：explorer 要求 `/select,"path"` 是
/// 一个整体 token，Rust 默认的参数转义会把 `/select,` 和路径分开加引号，
/// explorer 识别不出来。
///
/// `path` 直接拼进 raw_arg，评审确认过双引号内没法逃逸出去构造额外参数
/// （explorer 把 `/select,"..."` 当一个整体 token 解析，不存在 shell 那种
/// 分词/命令拼接的注入面）。不过 spawn 前照样校验一下路径存在——防的不是
/// 注入，是把这条命令喂给一个根本不存在的路径时 explorer 的行为不可控
/// （可能弹出无关的默认窗口），加固成本很低，顺手做。
#[cfg(target_os = "windows")]
#[tauri::command]
pub fn reveal_in_folder(path: String) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if !Path::new(&path).exists() {
        return Err("目标路径不存在".to_string());
    }
    let arg = format!("/select,\"{path}\"");
    std::process::Command::new("explorer")
        .raw_arg(arg)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub fn reveal_in_folder(_path: String) -> Result<(), String> {
    Err("目前只支持 Windows".to_string())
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
pub async fn rebuild_index(app: tauri::AppHandle, dir: String) -> Result<IndexStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    guard
        .run(move || {
            let target = PathBuf::from(&dir)
                .canonicalize()
                .map_err(|_| "目录不存在".to_string())?;
            let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
            crate::rebuild::ensure_rebuild_target_allowed(&index_dir, &target)?;
            crate::rebuild::perform_rebuild(&app, target)
        })
        .await
}

/// 添加一个索引根（多根索引，里程碑 7）。浮窗空态"添加文件夹"链接走这个
/// 命令——跟 `rebuild_index` 是姊妹命令：都由 `rebuild::perform_*` 实现、
/// 都用 `RebuildGuard` 防并发、都靠 `dowse://rebuild-progress` 事件直播进度，
/// 唯一区别是这个不动现有索引内容，只对新根做一次目录树 upsert。
#[tauri::command]
pub async fn add_root(app: tauri::AppHandle, dir: String) -> Result<IndexStatsDto, String> {
    let guard = app.state::<RebuildGuard>().inner().clone();
    guard
        .run(move || crate::rebuild::perform_add_root(&app, PathBuf::from(dir)))
        .await
}

/// 图钉固定开关：前端点了图钉按钮就调这个命令，把会话级的"抑制失焦自动
/// 隐藏"状态同步到 Rust 侧（见 autohide.rs 的 `AutoHideSuppressor`）。
/// 不落盘——重启应用后前端按钮状态和这里的计数器都回到初始值。
#[tauri::command]
pub fn set_pinned(suppressor: State<AutoHideSuppressor>, pinned: bool) {
    suppressor.set_pinned(pinned);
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
pub fn set_rules(
    exclude_dirs: Vec<String>,
    extra_text_exts: Vec<String>,
    max_file_mb: u64,
    skip_cloud_placeholders: Option<bool>,
) -> Result<dowse::IndexRules, String> {
    let dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    let mut rules = dowse::IndexRules {
        exclude_dirs,
        extra_text_exts,
        max_file_mb: max_file_mb.max(1),
        skip_cloud_placeholders: skip_cloud_placeholders.unwrap_or(true),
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
    pub autostart_enabled: bool,
    pub lang: String,
    pub theme: String,
}

/// 设置面板打开时拉一次通用区的全部初值（改键/自启/语言/主题）。
#[tauri::command]
pub fn get_config(app: tauri::AppHandle) -> SettingsDto {
    let cfg = app.state::<ConfigState>().get();
    let autostart_enabled = app.autolaunch().is_enabled().unwrap_or(false);
    SettingsDto {
        hotkey: cfg.hotkey,
        autostart_enabled,
        lang: cfg.lang,
        theme: cfg.theme,
    }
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
    let new_sc: Shortcut = hotkey
        .parse()
        .map_err(|e| format!("快捷键格式无法识别：{e}"))?;
    let state = app.state::<HotkeyState>();
    let old_sc = *state.0.lock().expect("hotkey mutex poisoned");
    // 没变化直接成功：避免"退了再注册同一个键"的无谓抖动，也兜住前端重复提交。
    if new_sc == old_sc {
        return Ok(());
    }

    let gs = app.global_shortcut();
    // 先退旧键。旧键当初可能压根没注册上（比如启动时就被占用），unregister
    // 报错无所谓，忽略。
    let _ = gs.unregister(old_sc);
    match gs.register(new_sc) {
        Ok(()) => {
            *state.0.lock().expect("hotkey mutex poisoned") = new_sc;
            app.state::<ConfigState>().set_hotkey(hotkey).map_err(|e| {
                format!("快捷键已即时生效，但写入配置失败（重启后会回到旧键）：{e}")
            })?;
            Ok(())
        }
        Err(err) => {
            // 回滚：新键没抢到，把旧键重新注册回去，维持改键前的可用状态。
            let _ = gs.register(old_sc);
            Err(format!("这个组合键可能已被其它程序占用，注册失败：{err}"))
        }
    }
}

/// 设置面板"开机自启"：复用托盘同一条实现（`tray::apply_autostart`），失败
/// （系统拒绝写注册表/LaunchAgent 等）把错误返回给前端好回滚 UI 勾选态。
#[tauri::command]
pub fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    crate::tray::apply_autostart(&app, enabled)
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
#[tauri::command]
pub fn get_storage_info(app: tauri::AppHandle) -> Result<StorageInfoDto, String> {
    crate::rebuild::build_storage_info(&app)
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
    app.opener()
        .open_path(dir.to_string_lossy().as_ref(), None::<&str>)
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
