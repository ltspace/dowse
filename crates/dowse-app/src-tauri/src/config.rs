use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// 落盘在 `%LOCALAPPDATA%\dowse\data\config.json`，独立于索引目录。
/// 设计文档明确本里程碑不做设置界面——所有配置走托盘菜单和这个文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// 上一次成功建索引的目标目录，托盘"重建索引"复用这个。
    pub target_dir: Option<PathBuf>,
    /// 设计文档要求"开机自启（可在托盘菜单关掉）"——默认开，用户关掉之后
    /// 重启应用不该又被悄悄打开。这个字段只记"用户是否主动关过"，
    /// 跟 autostart 插件自己的系统态分开：插件那边问的是"现在是不是开着"，
    /// 这边问的是"要不要在启动时把它摆回默认开"。
    #[serde(default)]
    pub autostart_user_disabled: bool,
    /// 全局呼出快捷键，格式跟 tauri-plugin-global-shortcut 的 `Shortcut::from_str`
    /// 一致（如 "Alt+Backquote"）。默认 Alt+`（反引号），原先的 Alt+Space
    /// 跟部分用户机器上的 PowerToys Run 冲突。设置面板"改键"改的就是这个字段。
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// 界面语言覆盖："auto"（默认）跟随系统 UI 语言，保持 0.7.0 起"纯跟随
    /// 系统"的行为不变；"zh"/"en" 把界面钉死为中/英。设置面板"界面语言"写
    /// 这个字段。前端 `lib/i18n.ts` 和 Rust 托盘 `i18n.rs` 都在**启动时**读它
    /// 决定语言，运行中不热切换——改完要重启才生效（热切换要把整套文案改成
    /// 响应式，本轮不做），所以这里只负责持久化选择。
    #[serde(default = "default_lang")]
    pub lang: String,
    /// 外观主题："auto"（默认，浅色系统→白昼画纸，深色系统→烟熏云母）、
    /// "light"（白昼画纸 Framed Sheet）或 "dark"（烟熏云母 Smoked Mica）。
    #[serde(default = "default_theme")]
    pub theme: String,
    /// 自定义索引存储根目录（Issue #71）。`None` 表示沿用默认数据目录
    /// `%LOCALAPPDATA%\dowse\data`；配置为自定义目录时，索引及兄弟状态文件
    /// 统一放在 `<storage_dir>\index*`，而 `config.json` 仍固定留在默认数据目录，
    /// 作为桌面端、CLI、MCP 共用的位置真源。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_dir: Option<PathBuf>,
    /// 用户拖大/缩小后的窗口逻辑尺寸 `(width, height)`（Issue #64）。
    /// 不记录最大化时的尺寸，保证重启或取消最大化后回到用户习惯的窗口大小。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_size: Option<(u32, u32)>,
    /// 用户拖动后的窗口左上角物理像素坐标 `(x, y)`（Issue #41）。
    /// `None` 表示沿用默认居中偏上位置；外接显示器拔除后若不再与任何可用工作区重叠，
    /// 呼出时会自动回退到当前显示器的居中偏上位置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_position: Option<(i32, i32)>,
    /// 图钉常驻（失焦不自动隐藏）开关持久化状态（Issue #41）。
    #[serde(default)]
    pub pinned: bool,
    /// 最近搜索历史（最新在前，上限 10 条），随 config.json 原子落盘，
    /// 避免强杀/异常退出时 WebView2 localStorage LevelDB 回滚旧记录。
    #[serde(default)]
    pub search_history: Vec<String>,
    /// 预览区点击行号 / Ctrl+Shift+Enter 时使用的编辑器选择：
    /// `"auto"`（默认自动检测）、`"system"`（仅用系统默认程序）、`"custom"`（自定义可执行文件）
    /// 或内建预设 ID（`"vscode"` / `"antigravity-ide"` / `"cursor"` 等）。
    #[serde(default = "default_line_editor")]
    pub line_editor: String,
    /// 选择 `"custom"` 时使用的自定义编辑器可执行文件路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_line_editor_path: Option<PathBuf>,
    /// 界面缩放比例（Issue #120），范围 0.8–1.5，默认 1.0（100%）。
    /// 由 WebView 原生 `set_zoom` 执行，不修改系统 DPI 缩放。
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f64,
}

pub const DEFAULT_UI_SCALE: f64 = 1.0;
pub const MIN_UI_SCALE: f64 = 0.8;
pub const MAX_UI_SCALE: f64 = 1.5;

/// 规范化界面缩放比例：非有限数或非正值回退 1.0，其余夹紧到 `[0.8, 1.5]` 并保留两位小数。
pub fn normalize_ui_scale(scale: f64) -> f64 {
    if !scale.is_finite() || scale <= 0.0 {
        return DEFAULT_UI_SCALE;
    }
    (scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE) * 100.0).round() / 100.0
}

pub const MAX_SEARCH_HISTORY: usize = 10;

/// 规范化搜索历史：去首尾空白、剔除空项、保留最先出现（最新）的唯一词、截断到上限 10 条。
pub fn normalize_search_history(entries: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(entries.len().min(MAX_SEARCH_HISTORY));
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
            continue;
        }
        out.push(trimmed.to_string());
        if out.len() >= MAX_SEARCH_HISTORY {
            break;
        }
    }
    out
}

fn default_hotkey() -> String {
    "Alt+Backquote".to_string()
}

fn default_lang() -> String {
    "auto".to_string()
}

fn default_theme() -> String {
    "auto".to_string()
}

fn default_line_editor() -> String {
    "auto".to_string()
}

fn default_ui_scale() -> f64 {
    DEFAULT_UI_SCALE
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            target_dir: None,
            autostart_user_disabled: false,
            hotkey: default_hotkey(),
            lang: default_lang(),
            theme: default_theme(),
            storage_dir: None,
            window_size: None,
            window_position: None,
            pinned: false,
            search_history: Vec::new(),
            line_editor: default_line_editor(),
            custom_line_editor_path: None,
            ui_scale: default_ui_scale(),
        }
    }
}

/// 默认数据目录 `%LOCALAPPDATA%\dowse\data`，存放 `config.json` 与默认索引。
pub fn default_storage_dir() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "dowse").context("拿不到用户数据目录")?;
    Ok(dirs.data_local_dir().to_path_buf())
}

fn config_path() -> Result<PathBuf> {
    Ok(default_storage_dir()?.join("config.json"))
}

/// 当前生效的索引存储根目录：若配置了自定义 `storage_dir` 则返回它，**绝不**
/// 因自定义盘符暂时断开而静默回退到系统盘；未配置时返回默认数据目录。
pub fn current_storage_dir() -> Result<PathBuf> {
    let default_dir = default_storage_dir()?;
    Ok(load()
        .storage_dir
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(default_dir))
}

/// 当前生效的索引目录（`<storage_dir>\index`），跟 CLI / MCP 共享同一套
/// `config.json` 解析口径。
pub fn index_dir() -> Result<PathBuf> {
    Ok(dowse::resolve_index_dir(&default_storage_dir()?))
}

pub fn load() -> AppConfig {
    let Ok(path) = config_path() else {
        return AppConfig::default();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return AppConfig::default();
    };
    let mut cfg: AppConfig = serde_json::from_slice(&bytes).unwrap_or_default();
    cfg.ui_scale = normalize_ui_scale(cfg.ui_scale);
    cfg
}

pub fn save(cfg: &AppConfig) -> Result<()> {
    let path = config_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(cfg)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes).context("写配置临时文件失败")?;
    std::fs::rename(&tmp, &path)
        .or_else(|_| {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(&path, &bytes)
        })
        .context("写配置文件失败")?;
    Ok(())
}

/// 进程内的配置缓存，避免每次读写都打开文件。
pub struct ConfigState(pub Mutex<AppConfig>);

impl ConfigState {
    pub fn new() -> Self {
        Self(Mutex::new(load()))
    }

    pub fn get(&self) -> AppConfig {
        self.0.lock().expect("config mutex poisoned").clone()
    }

    pub fn set_target_dir(&self, dir: PathBuf) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.target_dir = Some(dir);
        save(&guard)
    }

    pub fn set_autostart_user_disabled(&self, disabled: bool) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.autostart_user_disabled = disabled;
        save(&guard)
    }

    /// 设置面板"改键"落盘：传入的是已经被 `Shortcut::from_str` 验证过能解析
    /// 的字符串（见 `commands::set_hotkey` 里先解析、注册成功才写这里），
    /// 所以这层不再重复校验格式。
    pub fn set_hotkey(&self, hotkey: String) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.hotkey = hotkey;
        save(&guard)
    }

    /// 设置面板"界面语言"落盘。取值合法性（auto/zh/en）由 `commands::set_lang`
    /// 把关，这层只管持久化。
    pub fn set_lang(&self, lang: String) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.lang = lang;
        save(&guard)
    }

    /// 设置面板"外观主题"落盘（auto / light / dark），前端同时实时热切换。
    pub fn set_theme(&self, theme: String) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.theme = theme;
        save(&guard)
    }

    /// 设置面板"自定义索引存储位置"落盘：`None` 或等于默认数据目录时统一存为
    /// `None`，避免把系统默认路径硬编码进 `config.json`。
    pub fn set_storage_dir(&self, dir: Option<PathBuf>) -> Result<()> {
        let default_dir = default_storage_dir().ok();
        let normalized = dir.filter(|p| !p.as_os_str().is_empty()).filter(|p| {
            !default_dir
                .as_deref()
                .is_some_and(|d| dowse::same_root_path(p, d))
        });
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.storage_dir = normalized;
        save(&guard)
    }

    /// 持久化用户拖拽调整后的窗口逻辑尺寸（小于最小尺寸时拒绝写入，相同尺寸不重复落盘）。
    pub fn set_window_size(&self, width: u32, height: u32) -> Result<()> {
        let clamped = (
            width.max(crate::window_fx::MIN_WINDOW_WIDTH),
            height.max(crate::window_fx::MIN_WINDOW_HEIGHT),
        );
        let mut guard = self.0.lock().expect("config mutex poisoned");
        if guard.window_size == Some(clamped) {
            return Ok(());
        }
        guard.window_size = Some(clamped);
        save(&guard)
    }

    /// 持久化用户拖动后的窗口物理像素坐标（`None` 表示重置回默认居中偏上位置）。
    pub fn set_window_position(&self, position: Option<(i32, i32)>) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        if guard.window_position == position {
            return Ok(());
        }
        guard.window_position = position;
        save(&guard)
    }

    /// 持久化图钉常驻开关状态（相同值不重复落盘）。
    pub fn set_pinned(&self, pinned: bool) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        if guard.pinned == pinned {
            return Ok(());
        }
        guard.pinned = pinned;
        save(&guard)
    }

    /// 持久化规范化后的最近搜索历史（最新在前，相同列表不重复落盘）。
    pub fn set_search_history(&self, entries: Vec<String>) -> Result<Vec<String>> {
        let normalized = normalize_search_history(entries);
        let mut guard = self.0.lock().expect("config mutex poisoned");
        if guard.search_history == normalized {
            return Ok(normalized);
        }
        guard.search_history = normalized.clone();
        save(&guard)?;
        Ok(normalized)
    }

    /// 持久化行号跳转编辑器选择；当显式传入 `custom_path` 时一并更新自定义程序路径，
    /// 切换回其它选项时不清空已记忆的 `custom_line_editor_path`。
    pub fn set_line_editor(&self, line_editor: String, custom_path: Option<PathBuf>) -> Result<()> {
        let mut guard = self.0.lock().expect("config mutex poisoned");
        guard.line_editor = line_editor;
        if let Some(path) = custom_path {
            guard.custom_line_editor_path = (!path.as_os_str().is_empty()).then_some(path);
        }
        save(&guard)
    }

    /// 持久化界面缩放比例（Issue #120），规范化到 0.8–1.5，相同值不重复落盘。
    pub fn set_ui_scale(&self, scale: f64) -> Result<f64> {
        let normalized = normalize_ui_scale(scale);
        let mut guard = self.0.lock().expect("config mutex poisoned");
        if (guard.ui_scale - normalized).abs() < 1e-6 {
            return Ok(normalized);
        }
        guard.ui_scale = normalized;
        save(&guard)?;
        Ok(normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_transparency_settings_preserve_other_preferences() {
        let cfg: AppConfig = serde_json::from_str(r#"{"target_dir":"docs","transparency_enabled":true,"transparency_tier":"high","hotkey":"Ctrl+Space","lang":"en","autostart_user_disabled":true}"#).unwrap();
        assert_eq!(cfg.target_dir, Some(PathBuf::from("docs")));
        assert_eq!(cfg.hotkey, "Ctrl+Space");
        assert_eq!(cfg.lang, "en");
        assert!(cfg.autostart_user_disabled);
        assert!(cfg.storage_dir.is_none());
        let serialized = serde_json::to_string(&cfg).unwrap();
        assert!(!serialized.contains("transparency"));
        assert!(!serialized.contains("storage_dir"));
    }

    #[test]
    fn storage_dir_round_trips_in_app_config() {
        let cfg = AppConfig {
            storage_dir: Some(PathBuf::from(r"D:\DowseIndex")),
            window_size: Some((1120, 740)),
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.storage_dir, Some(PathBuf::from(r"D:\DowseIndex")));
        assert_eq!(parsed.window_size, Some((1120, 740)));
        assert_eq!(parsed.theme, "auto");
    }

    #[test]
    fn theme_round_trips_and_defaults_when_missing() {
        let legacy: AppConfig = serde_json::from_str(r#"{"lang":"zh"}"#).unwrap();
        assert_eq!(legacy.theme, "auto");

        let dark = AppConfig {
            theme: "dark".to_string(),
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&dark).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.theme, "dark");
    }

    #[test]
    fn window_position_and_pinned_default_on_legacy_json_and_round_trip() {
        let legacy: AppConfig = serde_json::from_str(r#"{"hotkey":"Alt+Backquote"}"#).unwrap();
        assert_eq!(legacy.window_position, None);
        assert!(!legacy.pinned);
        let legacy_serialized = serde_json::to_string(&legacy).unwrap();
        assert!(
            !legacy_serialized.contains("window_position"),
            "None 时不应写出 window_position 字段"
        );

        let custom = AppConfig {
            window_position: Some((-1680, 140)),
            pinned: true,
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.window_position, Some((-1680, 140)));
        assert!(parsed.pinned);
    }

    #[test]
    fn search_history_defaults_on_legacy_json_round_trips_and_normalizes() {
        let legacy: AppConfig = serde_json::from_str(r#"{"hotkey":"Alt+Backquote"}"#).unwrap();
        assert!(legacy.search_history.is_empty());

        let normalized = normalize_search_history(vec![
            "  dowse ".into(),
            "".into(),
            "   ".into(),
            "anygate".into(),
            "dowse".into(),
            "3".into(),
            "4".into(),
            "5".into(),
            "6".into(),
            "7".into(),
            "8".into(),
            "9".into(),
            "10".into(),
            "11".into(),
        ]);
        assert_eq!(
            normalized,
            vec!["dowse", "anygate", "3", "4", "5", "6", "7", "8", "9", "10"]
        );

        let populated = AppConfig {
            search_history: normalized.clone(),
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&populated).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.search_history, normalized);
    }

    #[test]
    fn line_editor_defaults_on_legacy_json_and_round_trips() {
        let legacy: AppConfig = serde_json::from_str(r#"{"hotkey":"Alt+Backquote"}"#).unwrap();
        assert_eq!(legacy.line_editor, "auto");
        assert_eq!(legacy.custom_line_editor_path, None);
        let legacy_serialized = serde_json::to_string(&legacy).unwrap();
        assert!(
            !legacy_serialized.contains("custom_line_editor_path"),
            "None 时不应写出 custom_line_editor_path 字段"
        );

        let custom = AppConfig {
            line_editor: "custom".to_string(),
            custom_line_editor_path: Some(PathBuf::from(
                r"C:\Program Files\Notepad++\notepad++.exe",
            )),
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.line_editor, "custom");
        assert_eq!(
            parsed.custom_line_editor_path,
            Some(PathBuf::from(r"C:\Program Files\Notepad++\notepad++.exe"))
        );
    }

    #[test]
    fn ui_scale_defaults_on_legacy_json_round_trips_and_normalizes() {
        let legacy: AppConfig = serde_json::from_str(r#"{"hotkey":"Alt+Backquote"}"#).unwrap();
        assert!((legacy.ui_scale - DEFAULT_UI_SCALE).abs() < 1e-9);

        let scaled = AppConfig {
            ui_scale: 1.2,
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&scaled).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert!((parsed.ui_scale - 1.2).abs() < 1e-9);

        assert!((normalize_ui_scale(f64::NAN) - 1.0).abs() < 1e-9);
        assert!((normalize_ui_scale(f64::INFINITY) - 1.0).abs() < 1e-9);
        assert!((normalize_ui_scale(-0.5) - 1.0).abs() < 1e-9);
        assert!((normalize_ui_scale(0.0) - 1.0).abs() < 1e-9);
        assert!((normalize_ui_scale(0.5) - 0.8).abs() < 1e-9);
        assert!((normalize_ui_scale(2.0) - 1.5).abs() < 1e-9);
        assert!((normalize_ui_scale(1.2000000000000002) - 1.2).abs() < 1e-9);
        assert!((normalize_ui_scale(1.25) - 1.25).abs() < 1e-9);
    }
}
