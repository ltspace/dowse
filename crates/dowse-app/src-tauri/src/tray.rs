use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::image::Image;
use tauri::menu::{
    CheckMenuItemBuilder, IsMenuItem, Menu, MenuItemBuilder, PredefinedMenuItem, Submenu,
};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::config::ConfigState;
use crate::indexing_status::{IndexingPhase, IndexingStatus, SyncSnapshot};
use crate::rebuild::RebuildGuard;
use crate::state::SearchState;
use crate::window_fx;

/// 任务栏是浅色还是深色，决定托盘剪影用哪一版（见图标说明第 4 节）。只在
/// 托盘图标构建时读一次，不做动态监听——运行中途切系统主题需要重启应用
/// 才能换剪影，这是本轮明确的取舍（任务书原话："动态监听不做"）。
#[cfg(target_os = "windows")]
fn taskbar_uses_light_theme() -> bool {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut value: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    // 任务栏（不是应用）的明暗跟的是 SystemUsesLightTheme，跟应用整体明暗的
    // AppsUseLightTheme 是两个独立的键——Win11 允许任务栏和应用窗口分别设置。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    // 键不存在（老版本 Windows）就落到"默认用 tray-dark"这条规则，
    // 跟第 4 节文档写的默认一致：Win11 开箱默认任务栏是深色。
    status == ERROR_SUCCESS && value != 0
}

#[cfg(not(target_os = "windows"))]
fn taskbar_uses_light_theme() -> bool {
    false
}

/// 剪影版没有底板，纯图形 + 透明背景。浅色任务栏配深色剪影（tray-light.png），
/// 深色任务栏配浅色剪影（tray-dark.png）——命名以"配哪种任务栏"而不是"剪影本身
/// 的颜色"为准，跟设计稿 icon-usage.md 第 4 节的文件命名保持一致。
///
/// `tauri::image::Image` 只接受已解码的 RGBA 像素，没有直接吃 PNG 字节的构造
/// 函数，这里用 `png` crate 手动解码内嵌的托盘图。
fn tray_icon_image() -> Image<'static> {
    let bytes: &[u8] = if taskbar_uses_light_theme() {
        include_bytes!("../icons/tray-light.png")
    } else {
        include_bytes!("../icons/tray-dark.png")
    };
    let (rgba, width, height) = decode_rgba_png(bytes);
    Image::new_owned(rgba, width, height)
}

/// 解码内嵌 PNG 为 RGBA8 像素。这两张图是打包进二进制的固定资源（不是运行时
/// 用户输入），解码失败说明打包本身出了问题，直接 panic 比悄悄显示空托盘图标
/// 更容易在开发阶段暴露——跟这个文件里其它内嵌资源的 `.expect()` 风格一致。
fn decode_rgba_png(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("内嵌托盘 PNG 应该是合法文件");
    let mut buf = vec![
        0u8;
        reader
            .output_buffer_size()
            .expect("PNG 应该带有明确的帧尺寸")
    ];
    let info = reader
        .next_frame(&mut buf)
        .expect("内嵌托盘 PNG 应该能正常解码首帧");
    buf.truncate(info.buffer_size());

    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        other => panic!("内嵌托盘 PNG 颜色类型不受支持: {other:?}（导出时应固定为 RGBA）"),
    };
    (rgba, info.width, info.height)
}

const MENU_SHOW: &str = "show";
const MENU_SETTINGS: &str = "settings";
const MENU_FOLDERS_ADD: &str = "folders_add";
const MENU_FOLDERS_MANAGE: &str = "folders_manage";
const TRAY_MAX_VISIBLE_ROOTS: usize = 10;
const MENU_AUTOSTART: &str = "autostart";
const MENU_HELP_GUIDE: &str = "help_guide";
const MENU_HELP_FEEDBACK: &str = "help_feedback";
const MENU_QUIT: &str = "quit";
/// 点"退出"后最多等后台监听多久。正常不到一秒；磁盘慢的时候多等一会儿，好把对账已经
/// 写好的部分保存下来。这段时间 UI 线程是阻塞的，所以先把窗口藏起来。
const QUIT_GRACE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const GUIDE_ZH_URL: &str = "https://lter.space/dowse/guide/";
const GUIDE_EN_URL: &str = "https://lter.space/dowse/en/guide/";
const FEEDBACK_URL: &str = "https://github.com/ltspace/dowse/issues/new/choose";
/// 每根一个动态子菜单，"重建"/"移除"两个动作项的 id 按 `{前缀}{根在
/// registered_roots() 里的下标}` 拼——菜单每次状态变化都整个重建（见
/// `refresh_menu`），下标只在"这次构建出来的菜单还没被下一次重建替换掉"
/// 这段时间内有效，点击时会重新读一次 `registered_roots()` 按下标取值，
/// 取不到（极端情况下菜单显示的瞬间根列表恰好变了）就提示重新打开菜单，
/// 不会误删/误重建到别的根。
const FOLDER_REBUILD_PREFIX: &str = "folder_rebuild::";
const FOLDER_REMOVE_PREFIX: &str = "folder_remove::";

/// 托盘图标句柄。多根索引（里程碑 7）之后菜单本身不再长期持有单个菜单项的
/// 句柄去做局部 `.set_text()`/`.set_checked()`——根的数量、每根的文档数、
/// 忙碌态都会变，改成"每次状态变化就整份重建 Menu，`set_menu` 整体换上去"
/// （`refresh_menu`），简单直接，不用为"这一项该不该跟着这次变化更新"操心。
pub struct TrayHandles {
    icon: TrayIcon<tauri::Wry>,
}

/// 是否有一次索引操作（全量重建/添加根/移除根/重建单根）正在进行——托盘
/// "索引文件夹"子菜单里跟根相关的动作项在忙碌期间整体置灰，防止重入。
pub struct TrayBusy(AtomicBool);

impl TrayBusy {
    pub fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn set(&self, busy: bool) {
        self.0.store(busy, Ordering::Release);
    }
}

/// 托盘图标 + 右键菜单：呼出 / 设置 / "索引文件夹"子菜单（每根一项 + 添加文件夹…）
/// / 开机自启开关 / 帮助与反馈 / 退出。进程常驻，浮窗
/// 只是 show/hide——托盘是用户确认"它还活着"、看一眼索引状态、做少数配置的
/// 入口。
pub fn build(app: &AppHandle) -> tauri::Result<()> {
    app.manage(TrayBusy::new());

    let menu = build_menu(app, false)?;
    let icon = tray_icon_image();

    let tray_icon = TrayIconBuilder::new()
        .icon(icon)
        .tooltip(crate::i18n::strings().idle_tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(handle_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && let Some(window) = tray.app_handle().get_webview_window("main")
            {
                window_fx::toggle_window(&window);
            }
        })
        .build(app)?;

    app.manage(TrayHandles { icon: tray_icon });

    Ok(())
}

/// 从当前状态（配置/自启/根列表/忙碌态）整份重建菜单树，换到托盘图标上。
/// 添加/移除/重建根完成后、忙碌态切换、自启配置变化时都调这个——
/// 单一入口，不用惦记"这次变化该更新菜单里的哪几项"。
pub fn refresh_menu(app: &AppHandle) {
    let Some(handles) = app.try_state::<TrayHandles>() else {
        return;
    };
    let busy = app
        .try_state::<TrayBusy>()
        .map(|b| b.get())
        .unwrap_or(false);
    match build_menu(app, busy) {
        Ok(menu) => {
            let _ = handles.icon.set_menu(Some(menu));
        }
        Err(err) => crate::logging::log_warn("tray", &format!("重建托盘菜单失败: {err}")),
    }
}

fn build_menu(app: &AppHandle, busy: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let autostart_enabled = crate::msix::is_autostart_enabled_cached(app);
    let s = crate::i18n::strings();

    let show_item = MenuItemBuilder::with_id(MENU_SHOW, s.menu_show).build(app)?;
    let settings_item = MenuItemBuilder::with_id(MENU_SETTINGS, s.menu_settings).build(app)?;
    let folders_submenu = build_folders_submenu(app, busy)?;

    let autostart_item = CheckMenuItemBuilder::with_id(MENU_AUTOSTART, s.menu_autostart)
        .checked(autostart_enabled)
        .build(app)?;
    let guide_item = MenuItemBuilder::with_id(MENU_HELP_GUIDE, s.help_guide).build(app)?;
    let feedback_item = MenuItemBuilder::with_id(MENU_HELP_FEEDBACK, s.help_feedback).build(app)?;
    let help_submenu =
        Submenu::with_items(app, s.help_submenu, true, &[&guide_item, &feedback_item])?;

    let quit_item = MenuItemBuilder::with_id(MENU_QUIT, s.menu_quit).build(app)?;

    Menu::with_items(
        app,
        &[
            &show_item,
            &settings_item,
            &folders_submenu,
            &PredefinedMenuItem::separator(app)?,
            &autostart_item,
            &PredefinedMenuItem::separator(app)?,
            &help_submenu,
            &PredefinedMenuItem::separator(app)?,
            &quit_item,
        ],
    )
}

fn split_tray_root_segments(display: &str) -> (String, Vec<String>) {
    let clean = display.trim_end_matches(['\\', '/']);
    if clean.is_empty() {
        return (display.to_string(), Vec::new());
    }
    let sep = if clean.contains('\\') || clean.as_bytes().get(1) == Some(&b':') {
        '\\'
    } else {
        '/'
    };
    let mut parts: Vec<String> = clean
        .split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    if parts.is_empty() {
        return (display.to_string(), Vec::new());
    }
    // 裸盘符如 "C:" 视作无目录段，直接保留盘符展示。
    if parts.len() == 1 && parts[0].ends_with(':') {
        return (format!("{}{sep}", parts.remove(0)), Vec::new());
    }
    (display.to_string(), parts)
}

/// 为托盘子菜单中的多个根目录生成简短展示名；仅同名目录向上补齐父级段以消歧。
pub(crate) fn tray_root_labels(roots: &[PathBuf]) -> Vec<String> {
    struct Entry {
        full_display: String,
        segments: Vec<String>,
        sep: char,
        depth: usize,
        label: String,
        exhausted: bool,
    }

    let mut entries: Vec<Entry> = roots
        .iter()
        .map(|root| {
            let display = dowse::display_path(&root.to_string_lossy());
            let sep = if display.contains('\\') || display.as_bytes().get(1) == Some(&b':') {
                '\\'
            } else {
                '/'
            };
            let (full_display, segments) = split_tray_root_segments(&display);
            let (label, exhausted) = if let Some(last) = segments.last() {
                (last.clone(), false)
            } else {
                (full_display.clone(), true)
            };
            Entry {
                full_display,
                segments,
                sep,
                depth: 1,
                label,
                exhausted,
            }
        })
        .collect();

    for _ in 0..32 {
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for entry in &entries {
            *counts.entry(entry.label.to_lowercase()).or_insert(0) += 1;
        }
        let mut changed = false;
        for entry in &mut entries {
            if entry.exhausted {
                continue;
            }
            if counts
                .get(&entry.label.to_lowercase())
                .copied()
                .unwrap_or(0)
                <= 1
            {
                continue;
            }
            entry.depth += 1;
            let next_label = if entry.depth <= entry.segments.len() {
                let start = entry.segments.len() - entry.depth;
                entry.segments[start..].join(&entry.sep.to_string())
            } else {
                entry.exhausted = true;
                entry.full_display.clone()
            };
            if next_label != entry.label {
                entry.label = next_label;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    entries.into_iter().map(|e| e.label).collect()
}

/// "索引文件夹"子菜单：最多展示前 10 个已注册根（每项标题为"简短目录名 · N 篇"，
/// 子项"重建"/"移除"），超过 10 个时附带"管理全部 N 个文件夹…"直跳设置页，
/// 末尾"添加文件夹…"。索引还没建过、或者 schema 需要重建（`registered_roots`
/// 读不出来）时没有根可列，子菜单只剩"添加文件夹…"一项。
fn build_folders_submenu(app: &AppHandle, busy: bool) -> tauri::Result<Submenu<tauri::Wry>> {
    let index_dir = crate::config::index_dir().ok();
    let roots = index_dir
        .as_deref()
        .map(crate::rebuild::effective_or_recoverable_roots)
        .unwrap_or_default();
    let searcher = index_dir
        .as_deref()
        .filter(|_| !roots.is_empty())
        .and_then(|dir| app.state::<SearchState>().acquire(dir));
    let can_mutate_single_root = !busy && searcher.is_some();

    let s = crate::i18n::strings();
    let labels = tray_root_labels(&roots);
    let mut items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = Vec::new();
    for (idx, root) in roots.iter().take(TRAY_MAX_VISIBLE_ROOTS).enumerate() {
        let docs = root_doc_count_with(searcher.as_deref(), root);
        let label = format!(
            "{} · {} {}",
            labels[idx],
            crate::rebuild::format_count(docs),
            s.root_docs_unit
        );
        let rebuild_item =
            MenuItemBuilder::with_id(format!("{FOLDER_REBUILD_PREFIX}{idx}"), s.rebuild_item)
                .enabled(can_mutate_single_root)
                .build(app)?;
        let remove_item =
            MenuItemBuilder::with_id(format!("{FOLDER_REMOVE_PREFIX}{idx}"), s.remove_item)
                .enabled(can_mutate_single_root)
                .build(app)?;
        let root_submenu = Submenu::with_items(app, label, true, &[&rebuild_item, &remove_item])?;
        items.push(Box::new(root_submenu));
    }

    if roots.len() > TRAY_MAX_VISIBLE_ROOTS {
        items.push(Box::new(PredefinedMenuItem::separator(app)?));
        let manage_label = format!(
            "{}{}{}",
            s.manage_all_folders_prefix,
            crate::rebuild::format_count(roots.len() as u64),
            s.manage_all_folders_suffix
        );
        let manage_item = MenuItemBuilder::with_id(MENU_FOLDERS_MANAGE, manage_label).build(app)?;
        items.push(Box::new(manage_item));
    }

    if !roots.is_empty() {
        items.push(Box::new(PredefinedMenuItem::separator(app)?));
    }
    let add_item = MenuItemBuilder::with_id(MENU_FOLDERS_ADD, s.add_folder_item)
        .enabled(!busy)
        .build(app)?;
    items.push(Box::new(add_item));

    let submenu_title = if roots.is_empty() {
        s.folders_submenu.to_string()
    } else {
        format!("{} ({})", s.folders_submenu, roots.len())
    };
    let refs: Vec<&dyn IsMenuItem<tauri::Wry>> = items.iter().map(|b| b.as_ref()).collect();
    Submenu::with_items(app, submenu_title, true, &refs)
}

pub(crate) fn root_doc_count_with(
    searcher: Option<&dowse::Searcher>,
    root: &std::path::Path,
) -> u64 {
    searcher.and_then(|s| s.count_under(root).ok()).unwrap_or(0)
}

pub(crate) fn root_doc_count(app: &AppHandle, root: &std::path::Path) -> u64 {
    let searcher = app.state::<SearchState>().acquire_current();
    root_doc_count_with(searcher.as_deref(), root)
}

/// 把托盘 tooltip 同步成 `IndexingStatus` 当前快照对应的文案——空闲时是
/// 默认的呼出提示，文本/OCR 两个阶段各自换成"索引中 N 篇"/"图片识别 N / M"，
/// 窗口不用开着也能瞟一眼进度（症状 2/3 的验收场景之一）。
pub fn refresh_tooltip(app: &AppHandle) {
    // set_tooltip waits for the UI thread when called from a worker. Posting the
    // entire update lets OCR exit even while the UI is waiting for workers.
    let app_for_update = app.clone();
    let _ = app.run_on_main_thread(move || refresh_tooltip_on_main(&app_for_update));
}

/// 目录放最后：系统会截断太长的提示，数字不能丢。
fn sync_tooltip(s: &crate::i18n::Strings, sync: &SyncSnapshot) -> String {
    let processed = crate::rebuild::format_count(sync.processed as u64);
    let count = match sync.total {
        Some(total) => format!(
            "{processed} / {}",
            crate::rebuild::format_count(total as u64)
        ),
        None => format!("{processed}{}", s.tooltip_sync_scanned_suffix),
    };
    format!("{}{count} · {}", s.tooltip_sync_prefix, sync.root)
}

fn refresh_tooltip_on_main(app: &AppHandle) {
    let Some(handles) = app.try_state::<TrayHandles>() else {
        return;
    };
    // Read at execution time: a queued OCR update must not overwrite a newer
    // rebuilding/idle state with a snapshot captured before shutdown.
    let snapshot = app.state::<IndexingStatus>().snapshot();
    let s = crate::i18n::strings();
    let sync = snapshot
        .sync
        .filter(|_| snapshot.phase != IndexingPhase::Text);
    let tooltip = match snapshot.phase {
        // 同步没完就退出要重做一部分，比图片识别更值得提醒。
        _ if let Some(sync) = &sync => sync_tooltip(s, sync),
        IndexingPhase::Idle => s.idle_tooltip.to_string(),
        IndexingPhase::Text => match snapshot.text_stage.as_str() {
            "scanning" => {
                if snapshot.text_processed > 0 {
                    format!(
                        "{}{}{}",
                        s.tooltip_scanning_prefix,
                        crate::rebuild::format_count(snapshot.text_processed as u64),
                        s.tooltip_scanning_suffix
                    )
                } else {
                    s.tooltip_scanning_idle.to_string()
                }
            }
            "committing" => s.tooltip_committing.to_string(),
            "merging" => s.tooltip_merging.to_string(),
            _ => match snapshot.text_total {
                Some(total) if total > 0 => format!(
                    "{}{} / {}",
                    s.tooltip_indexing_prefix,
                    crate::rebuild::format_count(snapshot.text_processed as u64),
                    crate::rebuild::format_count(total as u64),
                ),
                _ => format!(
                    "{}{}{}",
                    s.tooltip_indexing_prefix,
                    crate::rebuild::format_count(snapshot.text_processed as u64),
                    s.tooltip_indexing_suffix
                ),
            },
        },
        IndexingPhase::Ocr => format!(
            "{}{} / {}",
            s.tooltip_ocr_prefix,
            crate::rebuild::format_count(snapshot.ocr_processed as u64),
            crate::rebuild::format_count(snapshot.ocr_total as u64)
        ),
    };
    let _ = handles.icon.set_tooltip(Some(tooltip));
}

/// 索引操作（全量重建/添加根/移除根/重建单根）期间把忙碌态置上/置下，
/// 顺带整份重建一次菜单——`build_folders_submenu` 据此把根相关的动作项
/// 整体置灰/恢复，防止重入。
pub fn set_busy(app: &AppHandle, busy: bool) {
    if let Some(state) = app.try_state::<TrayBusy>() {
        state.set(busy);
    }
    refresh_menu(app);
}

/// 开机自启的单一实现：托盘"开机自启"菜单项和设置面板的 `set_autostart`
/// 命令共用。传入目标状态（托盘那边先读当前态再取反调进来）。`enable` 落地
/// 后同步记下 `autostart_user_disabled`——下次启动"默认开"逻辑只在"用户没
/// 主动关过"时才生效，不能覆盖用户选择。成功/失败都 `refresh_menu` 让托盘
/// 勾选态跟真实状态一致；失败把错误返回给调用方（命令据此报给前端）。
pub fn apply_autostart(app: &AppHandle, enable: bool) -> Result<(), String> {
    let res = crate::msix::set_autostart_enabled(app, enable);
    let out = match res {
        Ok(()) => {
            let _ = app
                .state::<ConfigState>()
                .set_autostart_user_disabled(!enable);
            Ok(())
        }
        Err(err) => {
            crate::logging::log_warn("tray", &format!("切换开机自启失败: {err}"));
            Err(err)
        }
    };
    refresh_menu(app);
    out
}

fn handle_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    let id = event.id().as_ref();
    match id {
        MENU_SHOW => {
            if let Some(window) = app.get_webview_window("main") {
                window_fx::show_window(&window);
            }
        }
        MENU_SETTINGS => {
            if let Some(window) = app.get_webview_window("main") {
                window_fx::show_window(&window);
                let _ = window.emit("dowse://open-settings", ());
            }
        }
        MENU_FOLDERS_ADD => add_folder(app),
        MENU_FOLDERS_MANAGE => {
            if let Some(window) = app.get_webview_window("main") {
                window_fx::show_window(&window);
                let _ = window.emit("dowse://open-settings", "rules");
            }
        }
        MENU_AUTOSTART => {
            // 托盘是 toggle 语义：从内存缓存取当前态再投递到后台工作线程切换，杜绝阻塞主 UI STA 线程。
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let enabled = crate::msix::is_autostart_enabled_cached(&app);
                let _ = apply_autostart(&app, !enabled);
            });
        }
        MENU_HELP_GUIDE => {
            let url = match crate::i18n::lang() {
                crate::i18n::Lang::Zh => GUIDE_ZH_URL,
                crate::i18n::Lang::En => GUIDE_EN_URL,
            };
            if let Err(err) = app.opener().open_url(url, None::<&str>) {
                crate::logging::log_warn("tray", &format!("打开使用指南失败: {err}"));
            }
        }
        MENU_HELP_FEEDBACK => {
            if let Err(err) = app.opener().open_url(FEEDBACK_URL, None::<&str>) {
                crate::logging::log_warn("tray", &format!("打开反馈页面失败: {err}"));
            }
        }
        MENU_QUIT => {
            window_fx::flush_pending_window_position(app);
            for window in app.webview_windows().values() {
                let _ = window.hide();
            }
            if !app
                .state::<crate::watcher::WatchController>()
                .stop_within(QUIT_GRACE_TIMEOUT)
            {
                crate::logging::log_info("tray", "后台监听未能及时停止，直接退出");
            }
            app.exit(0);
        }
        _ if id.starts_with(FOLDER_REBUILD_PREFIX) => {
            if let Ok(idx) = id[FOLDER_REBUILD_PREFIX.len()..].parse::<usize>() {
                rebuild_folder(app, idx);
            }
        }
        _ if id.starts_with(FOLDER_REMOVE_PREFIX) => {
            if let Ok(idx) = id[FOLDER_REMOVE_PREFIX.len()..].parse::<usize>() {
                remove_folder(app, idx);
            }
        }
        _ => {}
    }
}

/// 按菜单构建时的下标重新读一次当前根列表取值——菜单从"这次重建"到"用户
/// 点击"之间理论上可能又发生了一次根变化（比如恰好另一次操作也完成了），
/// 下标失配（越界）时返回 `None`，调用方据此提示用户重新打开菜单，不会
/// 误伤到下标对应的、实际上是另一个根。
fn resolve_root_by_index(idx: usize) -> Option<PathBuf> {
    let index_dir = crate::config::index_dir().ok()?;
    let roots = dowse::registered_roots(&index_dir).ok()?;
    roots.into_iter().nth(idx)
}

/// 托盘"添加文件夹…"：弹系统目录选择器，选定后视索引现状决定走哪条路——
/// 索引还没建过（`registered_roots` 读不出来，包含"从没建过"和"schema
/// 需要重建"两种情形）就走全量重建的引导流程（等价于浮窗空态"选择目录并
/// 建索引"）；已经有索引就走 `add_root`（多根索引核心操作，不动现有内容）。
/// 两条路径统一在这里判断，托盘和浮窗（`commands::add_root`）复用同一个
/// 判断，不会出现"这个入口忘了判断该走哪条路"的偏差。
fn add_folder(app: &AppHandle) {
    if !app.state::<RebuildGuard>().try_begin() {
        return;
    }
    let app = app.clone();
    app.dialog()
        .file()
        .set_title(crate::i18n::strings().dialog_pick_folder)
        .pick_folder(move |folder| {
            let Some(folder) = folder else {
                app.state::<RebuildGuard>().end();
                return;
            };
            let Ok(target) = folder.into_path() else {
                app.state::<RebuildGuard>().end();
                return;
            };
            spawn_add_or_bootstrap(&app, target);
        });
}

fn spawn_add_or_bootstrap(app: &AppHandle, target: PathBuf) {
    let app = app.clone();
    std::thread::spawn(move || {
        let result = crate::rebuild::perform_add_or_bootstrap(&app, target);
        app.state::<RebuildGuard>().end();
        match result {
            Ok(stats) => {
                let _ = app.emit("dowse://rebuild-done", stats.indexed);
            }
            Err(err) => {
                let _ = app.emit("dowse://rebuild-error", err);
            }
        }
    });
}

/// 托盘每根子菜单的"重建"动作：按下标解出根路径，走
/// `rebuild::perform_rebuild_root`（= 移除根 + 添加根），成功/失败复用
/// `dowse://rebuild-done`/`dowse://rebuild-error` 事件，浮窗开着的话会照常
/// 收到刷新（跟托盘触发全量重建的既有事件通道一致）。
fn rebuild_folder(app: &AppHandle, idx: usize) {
    if !app.state::<RebuildGuard>().try_begin() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let outcome = resolve_root_by_index(idx)
            .ok_or_else(|| crate::i18n::strings().stale_root_error.to_string())
            .and_then(|root| crate::rebuild::perform_rebuild_root(&app, root));
        app.state::<RebuildGuard>().end();
        match outcome {
            Ok(stats) => {
                let _ = app.emit("dowse://rebuild-done", stats.indexed);
            }
            Err(err) => {
                let _ = app.emit("dowse://rebuild-error", err);
            }
        }
    });
}

/// 托盘每根子菜单的"移除"动作：按下标解出根路径，走
/// `rebuild::perform_remove_root`。移除没有"收录数"可言，成功时走独立的
/// `dowse://root-removed` 事件（携带删除的文档数），失败复用
/// `dowse://rebuild-error`（错误文案本身已经足够说明是哪类操作失败）。
fn remove_folder(app: &AppHandle, idx: usize) {
    if !app.state::<RebuildGuard>().try_begin() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let outcome = resolve_root_by_index(idx)
            .ok_or_else(|| crate::i18n::strings().stale_root_error.to_string())
            .and_then(|root| crate::rebuild::perform_remove_root(&app, root));
        app.state::<RebuildGuard>().end();
        match outcome {
            Ok(stats) => {
                let _ = app.emit("dowse://root-removed", stats.removed);
            }
            Err(err) => {
                let _ = app.emit("dowse://rebuild-error", err);
            }
        }
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    #[test]
    #[allow(deprecated)] // Pump the real Windows runtime without launching the app.
    fn tooltip_worker_exits_before_ui_processes_update() {
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows.clear();
        context.config_mut().identifier = "com.dowse.tooltip-regression".into();
        let mut app = tauri::Builder::default()
            .any_thread()
            .manage(IndexingStatus::new())
            .build(context)
            .unwrap();
        // No application plugins, watcher, index or visible window are started.
        let icon = TrayIconBuilder::new().build(app.handle()).unwrap();
        icon.set_visible(false).unwrap();
        app.manage(TrayHandles { icon });
        app.state::<IndexingStatus>().begin_ocr(12);

        let handle = app.handle().clone();
        let (done_tx, done_rx) = mpsc::channel();
        let ui_ran = Arc::new(AtomicBool::new(false));
        let ui_flag = ui_ran.clone();
        let worker = std::thread::spawn(move || {
            refresh_tooltip(&handle);
            handle
                .run_on_main_thread(move || ui_flag.store(true, Ordering::Release))
                .unwrap();
            done_tx.send(()).unwrap();
        });

        // This is the old deadlock condition: UI waits for worker without pumping
        // messages. The worker must finish despite the pending tooltip update.
        let exited_before_pump = done_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        let ran_before_pump = ui_ran.load(Ordering::Acquire);
        app.state::<IndexingStatus>().begin_text();
        // Drain even on failure, so the old blocking implementation can exit.
        for _ in 0..3 {
            app.run_iteration(|_, _| {});
        }
        worker.join().unwrap();
        assert!(
            exited_before_pump,
            "tooltip update waited for UI and blocked worker shutdown"
        );
        assert!(!ran_before_pump);
        assert!(ui_ran.load(Ordering::Acquire));
    }

    #[test]
    fn tray_root_labels_use_basename_and_disambiguate_duplicates() {
        let labels = tray_root_labels(&[
            PathBuf::from(r"\\?\C:\Users\lut\blog"),
            PathBuf::from(r"C:\Users\lut\work\api"),
            PathBuf::from(r"C:\Users\lut\personal\Api"),
            PathBuf::from(r"D:\"),
        ]);
        assert_eq!(labels, vec!["blog", r"work\api", r"personal\Api", r"D:\"]);
    }
}
