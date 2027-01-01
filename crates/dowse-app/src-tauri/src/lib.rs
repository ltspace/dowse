mod autohide;
mod commands;
mod config;
mod context_menu;
mod editor;
mod file_icons;
mod highlight;
mod hotkey;
mod i18n;
mod indexing_status;
mod logging;
mod msix;
#[cfg(windows)]
mod native_autohide;
mod perf;
mod rebuild;
mod state;
mod tray;
mod watcher;
mod window_fx;

use std::sync::Mutex;

use tauri::{Manager, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use autohide::AutoHideSuppressor;
use config::ConfigState;
use context_menu::ContextMenuTarget;
use file_icons::FileIconCache;
use indexing_status::IndexingStatus;
use perf::HotkeyPerfState;
use rebuild::RebuildGuard;
use state::SearchState;
use watcher::WatchController;

/// 当前生效的全局呼出快捷键。启动时初始化成配置里的键，设置面板"改键"
/// （`commands::set_hotkey`）注册成功后更新它——全局快捷键回调据此判断收到
/// 的到底是不是我们这一个呼出键。之所以要一份可更新的共享态、而不是像从前
/// 那样把 `toggle` 常量 move 进回调：改键后新键跟旧常量必然失配，回调会认不
/// 出新键；把"当前键"放进 State，改键时更新一处，回调每次现读，就不会失配。
pub struct HotkeyState(pub Mutex<Shortcut>);

/// 默认全局呼出快捷键：Alt+`（反引号）。原先是 Alt+Space，跟部分用户机器上的
/// PowerToys Run 冲突，改成配置项后这个只是兜底默认值和解析失败时的回退。
fn default_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::ALT), Code::Backquote)
}

/// 从配置里的字符串解析快捷键，解析失败（比如手改配置文件写错了格式）
/// 就回退到默认值，不能让整个应用起不来。
fn parse_shortcut(hotkey: &str) -> Shortcut {
    hotkey.parse().unwrap_or_else(|err| {
        logging::log_warn(
            "startup",
            &format!("解析快捷键配置 \"{hotkey}\" 失败，回退到默认值: {err}"),
        );
        default_shortcut()
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 越早越好：这一步之后所有的 eprintln!/println!（包括 dowse 内部
    // 各处排障日志）才会落进 `%LOCALAPPDATA%\dowse\logs\dowse.log`，
    // 而不是消失在 GUI 子系统没有控制台的黑洞里（见 logging.rs 的文档）。
    logging::init();

    // 配置里存的是物理键位，注册前按当前键盘布局换算（见 hotkey.rs）。
    let physical = parse_shortcut(&config::load().hotkey);
    let toggle = hotkey::resolve(physical).unwrap_or(physical);

    tauri::Builder::default()
        // Register first: a second launch must not create another tray,
        // index watcher or global shortcut registration.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                window_fx::show_window(&window);
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    // 全程只注册一个快捷键（改键时先退旧再注册新），但仍跟当前
                    // 生效的呼出键（HotkeyState）比一次：既防御未来注册多个快捷键
                    // 的情况，也明确"只认呼出键"。当前键改键后会变，所以现读 State
                    // 而不是比一个启动时定死的常量。
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let current = *app
                        .state::<HotkeyState>()
                        .0
                        .lock()
                        .expect("hotkey mutex poisoned");
                    if *shortcut != current {
                        return;
                    }
                    if let Some(window) = app.get_webview_window("main") {
                        // 呼出延迟埋点的起点：热键回调刚进来的这一刻。只在窗口当前
                        // 不可见（即将变成"显示"而不是"隐藏"）时标记——toggle 同时
                        // 承担两种职责，隐藏路径不该污染下一次呼出的计时基准。
                        if !window.is_visible().unwrap_or(false) {
                            app.state::<HotkeyPerfState>().mark_hotkey_show();
                        }
                        window_fx::toggle_window(&window);
                    }
                })
                .build(),
        )
        .manage(ConfigState::new())
        .manage(HotkeyState(Mutex::new(toggle)))
        .manage(SearchState::load_initial())
        .manage(WatchController::new())
        .manage(FileIconCache::new())
        .manage(AutoHideSuppressor::new())
        .manage(ContextMenuTarget::new())
        .manage(IndexingStatus::new())
        .manage(RebuildGuard::new())
        .manage(HotkeyPerfState::new())
        .manage(window_fx::WindowPositionTracker::new())
        .invoke_handler(tauri::generate_handler![
            commands::index_status,
            commands::indexing_status,
            commands::search,
            commands::preview,
            commands::detect_line_editor,
            commands::get_line_editor_settings,
            commands::set_line_editor,
            commands::open_file_at_line,
            commands::open_file,
            commands::reveal_in_folder,
            commands::inspect_folder,
            commands::rebuild_index,
            commands::add_root,
            commands::list_indexed_roots,
            commands::set_indexed_root_options,
            commands::rebuild_single_root,
            commands::remove_indexed_root,
            commands::rebuild_all_roots,
            commands::get_recommended_dirs,
            commands::get_hotkey,
            commands::get_rules,
            commands::set_rules,
            commands::get_config,
            commands::get_search_history,
            commands::set_search_history,
            commands::set_hotkey,
            commands::set_autostart,
            commands::set_lang,
            commands::set_theme,
            commands::set_ui_scale,
            commands::get_storage_info,
            commands::migrate_storage,
            commands::open_storage_dir,
            commands::file_icon,
            commands::set_pinned,
            commands::toggle_maximize,
            commands::is_maximized,
            commands::save_window_size,
            commands::reset_window_position,
            commands::get_mcp_info,
            commands::open_external_url,
            commands::hide_window,
            commands::report_shown_perf,
            commands::report_search_perf,
            context_menu::show_result_context_menu,
        ])
        .on_page_load(|webview, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
                && webview.label() == "main"
            {
                let scale = webview.app_handle().state::<ConfigState>().get().ui_scale;
                window_fx::apply_webview_ui_scale(webview, scale);
            }
        })
        .setup(move |app| {
            // 快捷键抢注册失败（常见原因：被输入法或别的常驻工具占用了）
            // 不该让整个应用起不来——托盘的"呼出"菜单项还能用，把错误打到日志就行。
            match app.global_shortcut().register(toggle) {
                Ok(()) => logging::log_info("startup", &format!("已注册全局呼出快捷键: {toggle}")),
                Err(err) => logging::log_warn(
                    "startup",
                    &format!("注册 {toggle} 全局快捷键失败，可能被别的程序占用了: {err}"),
                ),
            }

            let window = app
                .get_webview_window("main")
                .expect("tauri.conf.json 里定义的 main 窗口应该存在");

            // 结果行右键菜单（context_menu::show_result_context_menu）在这个窗口上
            // popup，选中项通过这里回调；托盘菜单是另一套独立的事件注册，见 tray.rs。
            window.on_menu_event(context_menu::handle_context_menu_event);

            #[cfg(windows)]
            native_autohide::install(&window)?;

            let cfg = app.state::<ConfigState>().get();
            if cfg.pinned {
                app.state::<AutoHideSuppressor>().set_pinned(true);
            }
            #[cfg(windows)]
            window_fx::apply_rounded_corners(&window);
            window_fx::apply_window_theme(&window, &cfg.theme);
            window_fx::apply_ui_scale(&window, cfg.ui_scale);
            window_fx::restore_saved_size(&window, &cfg);
            let _ = window_fx::restore_or_center_position(&window);

            // 先以内存初值无阻塞构建托盘，随后把开机自启探测与默认开启放到独立后台线程异步完成，
            // 彻底杜绝在主 UI STA 线程同步调用 WinRT `StartupTask` `.join()` 阻塞消息循环。
            tray::build(app.handle())?;

            let app_for_autostart = app.handle().clone();
            let autostart_user_disabled = cfg.autostart_user_disabled;
            std::thread::spawn(move || {
                let enabled = msix::refresh_autostart_cache(&app_for_autostart);
                if !autostart_user_disabled
                    && !enabled
                    && let Err(err) = msix::set_autostart_enabled(&app_for_autostart, true)
                {
                    logging::log_warn("startup", &format!("默认开启开机自启失败: {err}"));
                }
                tray::refresh_menu(&app_for_autostart);
            });

            // 常驻监听：读索引里注册的根，同步放行 `assetProtocol` 图片预览目录白名单、
            // 对齐离线 OCR 队列进度快照，再启动对账与实时监听。
            if let Ok(index_dir) = config::index_dir() {
                let _ = dowse::cleanup_stale_generations(&index_dir);
                rebuild::sync_asset_protocol_roots(app.handle(), &index_dir);
                if let Ok(roots) = dowse::registered_roots(&index_dir) {
                    app.state::<WatchController>().start(
                        app.handle().clone(),
                        index_dir.clone(),
                        roots,
                    );
                }
                rebuild::sync_ocr_indexing_status(app.handle(), &index_dir);
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Moved(pos) = event {
                window_fx::handle_window_moved(window, *pos);
            }
            // Windows uses top-level activation, not WebView keyboard focus.
            // Native move/resize temporarily moves focus away from the WebView.
            #[cfg(not(windows))]
            if let WindowEvent::Focused(false) = event {
                if !window.state::<AutoHideSuppressor>().is_suppressed() {
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
pub(crate) fn enable_fast_test_walkdir() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // 避免管理员环境下单元测试反复全卷扫描 C:\ 百万级 MFT 记录（见 dowse::volume::FORCE_SLOW_LANE_ENV）。
        unsafe {
            std::env::set_var("DOWSE_FORCE_SLOW_LANE", "1");
        }
    });
}
