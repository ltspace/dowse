//! 托盘菜单、原生右键菜单等 Rust 侧界面文案的中英双语，跟随系统 UI 语言：
//! `GetUserDefaultUILanguage` 的主语言是中文（LANG_CHINESE）走中文，其余一律
//! 英文。判定只做一次并缓存（`OnceLock`），没有运行时切换、没有设置项。跟前端
//! `lib/i18n.ts` 是对称的两套（各自平台各自检测），不共享数据。开发者面向的
//! `eprintln!` 诊断日志不在此列，仍按仓库惯例保留中文。

use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

#[cfg(target_os = "windows")]
fn detect_lang() -> Lang {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    // LANGID 低 10 位是主语言 ID；中文（简繁及各地区变体）主语言都是
    // LANG_CHINESE = 0x04，用它一刀切判定"是不是中文系统"，不细分地区。
    let langid = unsafe { GetUserDefaultUILanguage() };
    if (langid & 0x3ff) == 0x04 {
        Lang::Zh
    } else {
        Lang::En
    }
}

#[cfg(not(target_os = "windows"))]
fn detect_lang() -> Lang {
    Lang::En
}

/// 当前进程生效的界面语言，首次调用时解析一次后缓存。
pub fn lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(resolve_lang)
}

/// 语言解析：设置面板可以把界面语言钉死（写进 `config.lang`），config 是
/// 权威存储。这里在进程首次取语言时读一次配置——显式选了 "zh"/"en" 就用它，
/// "auto"/没配过才回落到系统 UI 语言检测。只解析一次（`OnceLock` 缓存），
/// 运行中改了配置也不热切，跟设置面板"改语言重启后生效"的交互一致。这里读
/// 文件（`config::load`）而不是 `ConfigState`，是为了让不持有 `AppHandle` 的
/// `strings()` 调用点也能用；首次之外不再重复读，多一次启动期文件读可忽略。
fn resolve_lang() -> Lang {
    match crate::config::load().lang.as_str() {
        "zh" => Lang::Zh,
        "en" => Lang::En,
        _ => detect_lang(),
    }
}

/// 所有 Rust 侧界面可见文案的一张表。字段全是 `&'static str`，带插值的地方
/// （tooltip、每根文档数）拆成前后缀，由调用方 `format!` 拼。
pub struct Strings {
    pub idle_tooltip: &'static str,
    pub menu_show: &'static str,
    pub menu_settings: &'static str,
    pub menu_autostart: &'static str,
    pub help_submenu: &'static str,
    pub help_guide: &'static str,
    pub help_feedback: &'static str,
    pub menu_quit: &'static str,
    pub folders_submenu: &'static str,
    /// 每根子菜单标题里文档数的单位，拼成 "{路径} · {数量} {单位}"。
    pub root_docs_unit: &'static str,
    pub rebuild_item: &'static str,
    pub remove_item: &'static str,
    pub manage_all_folders_prefix: &'static str,
    pub manage_all_folders_suffix: &'static str,
    pub add_folder_item: &'static str,
    /// 扫描目录阶段 tooltip（未发现文件时）。
    pub tooltip_scanning_idle: &'static str,
    /// 扫描目录阶段 tooltip（发现文件后），拼成 "{prefix}{数量}{suffix}"。
    pub tooltip_scanning_prefix: &'static str,
    pub tooltip_scanning_suffix: &'static str,
    /// 文本索引 tooltip 拼成 "{prefix}{数量}{suffix}"（总数未知时）或 "{prefix}{数量} / {总数}"。
    pub tooltip_indexing_prefix: &'static str,
    pub tooltip_indexing_suffix: &'static str,
    /// 提交索引阶段 tooltip。
    pub tooltip_committing: &'static str,
    /// 段合并优化阶段 tooltip。
    pub tooltip_merging: &'static str,
    /// 目录同步 tooltip 拼成 "{prefix}{已写入} / {总数} · {目录}"，扫描时是 "{prefix}{数量}{suffix} · {目录}"。
    pub tooltip_sync_prefix: &'static str,
    pub tooltip_sync_scanned_suffix: &'static str,
    /// 图片识别 tooltip 拼成 "{prefix}{已处理} / {总数}"。
    pub tooltip_ocr_prefix: &'static str,
    pub dialog_pick_folder: &'static str,
    pub stale_root_error: &'static str,
    pub ctx_open: &'static str,
    pub ctx_reveal: &'static str,
    pub ctx_copy_path: &'static str,
    pub ctx_copy_name: &'static str,
    pub exec_warn_title: &'static str,
    pub exec_warn_prefix: &'static str,
    pub exec_warn_suffix: &'static str,
    pub script_editor_required_error: &'static str,
    pub hotkey_invalid_error: &'static str,
    pub hotkey_layout_error: &'static str,
    pub hotkey_not_saved_error: &'static str,
    pub hotkey_taken_error: &'static str,
    /// `{}` 处填盘符。
    pub drive_not_connected_error: &'static str,
    pub different_drive_error: &'static str,
    pub file_missing_error: &'static str,
}

const ZH: Strings = Strings {
    idle_tooltip: "dowse — Alt+` 呼出",
    menu_show: "呼出",
    menu_settings: "设置…",
    menu_autostart: "开机自启",
    help_submenu: "帮助与反馈",
    help_guide: "使用指南",
    help_feedback: "报告问题或提出建议…",
    menu_quit: "退出",
    folders_submenu: "索引文件夹",
    root_docs_unit: "篇",
    rebuild_item: "重建",
    remove_item: "移除",
    manage_all_folders_prefix: "管理全部 ",
    manage_all_folders_suffix: " 个文件夹…",
    add_folder_item: "添加文件夹…",
    tooltip_scanning_idle: "dowse — 扫描文件中…",
    tooltip_scanning_prefix: "dowse — 扫描文件中 ",
    tooltip_scanning_suffix: " 个",
    tooltip_indexing_prefix: "dowse — 索引中 ",
    tooltip_indexing_suffix: " 篇",
    tooltip_committing: "dowse — 正在提交索引…",
    tooltip_merging: "dowse — 正在优化索引…",
    tooltip_sync_prefix: "dowse — 同步中 ",
    tooltip_sync_scanned_suffix: " 个文件已比对",
    tooltip_ocr_prefix: "dowse — 图片识别 ",
    dialog_pick_folder: "选择要索引的文件夹",
    stale_root_error: "找不到这个索引根，菜单可能已过期，请重新打开托盘菜单",
    ctx_open: "打开",
    ctx_reveal: "打开所在文件夹",
    ctx_copy_path: "复制完整路径",
    ctx_copy_name: "复制文件名",
    exec_warn_title: "dowse — 安全确认",
    exec_warn_prefix: "即将直接运行可执行文件或脚本：\n\n",
    exec_warn_suffix: "\n\n运行不受信任的脚本可能修改系统或带来安全风险。确定要执行吗？",
    script_editor_required_error: "已拦截直接运行脚本或可执行文件；请在「设置 → 通用」中配置文本编辑器后再查看源码。",
    hotkey_invalid_error: "快捷键格式无法识别：",
    hotkey_layout_error: "当前键盘布局下这个键不能用作全局快捷键，请换一个",
    hotkey_not_saved_error: "快捷键已即时生效，但写入配置失败（重启后会回到旧键）：",
    hotkey_taken_error: "这个组合键可能已被其它程序占用，注册失败：",
    drive_not_connected_error: "磁盘 {} 未连接",
    different_drive_error: "{} 现在是另一个磁盘，请连接这个文件所在的磁盘",
    file_missing_error: "文件已被移动或删除",
};

const EN: Strings = Strings {
    idle_tooltip: "dowse — Alt+` to open",
    menu_show: "Show dowse",
    menu_settings: "Settings…",
    menu_autostart: "Launch at startup",
    help_submenu: "Help & feedback",
    help_guide: "User guide",
    help_feedback: "Report a problem or suggest an idea…",
    menu_quit: "Quit",
    folders_submenu: "Indexed folders",
    root_docs_unit: "docs",
    rebuild_item: "Rebuild",
    remove_item: "Remove",
    manage_all_folders_prefix: "Manage all ",
    manage_all_folders_suffix: " folders…",
    add_folder_item: "Add folder…",
    tooltip_scanning_idle: "dowse — scanning files…",
    tooltip_scanning_prefix: "dowse — scanning ",
    tooltip_scanning_suffix: " files",
    tooltip_indexing_prefix: "dowse — indexing ",
    tooltip_indexing_suffix: " docs",
    tooltip_committing: "dowse — committing index…",
    tooltip_merging: "dowse — optimizing index…",
    tooltip_sync_prefix: "dowse — syncing ",
    tooltip_sync_scanned_suffix: " files compared",
    tooltip_ocr_prefix: "dowse — image OCR ",
    dialog_pick_folder: "Choose a folder to index",
    stale_root_error: "Could not find this index root. The menu may be stale; reopen the tray menu.",
    ctx_open: "Open",
    ctx_reveal: "Reveal in File Explorer",
    ctx_copy_path: "Copy full path",
    ctx_copy_name: "Copy file name",
    exec_warn_title: "dowse — Security Warning",
    exec_warn_prefix: "You are about to execute a script or program:\n\n",
    exec_warn_suffix: "\n\nRunning untrusted scripts or executables can harm your system. Do you want to run it?",
    script_editor_required_error: "Blocked direct execution of script or executable file. Configure a text editor in Settings → General to inspect it safely.",
    hotkey_invalid_error: "unrecognized shortcut: ",
    hotkey_layout_error: "this key cannot be used in a global shortcut with the current keyboard layout. Choose another one",
    hotkey_not_saved_error: "the new shortcut works now, but it could not be saved and will be lost at the next start: ",
    hotkey_taken_error: "another program may already use this shortcut: ",
    drive_not_connected_error: "drive {} is not connected",
    different_drive_error: "{} is now a different drive. Connect the drive that holds this file",
    file_missing_error: "the file was moved or deleted",
};

/// 当前语言对应的整张文案表。
pub fn strings() -> &'static Strings {
    match lang() {
        Lang::Zh => &ZH,
        Lang::En => &EN,
    }
}
