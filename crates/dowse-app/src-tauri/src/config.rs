use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

static CONFIG_TMP_SEQ: AtomicU64 = AtomicU64::new(0);
const CONFIG_READ_RETRIES: usize = 4;
const CONFIG_READ_RETRY_DELAY: Duration = Duration::from_millis(15);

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
    let cfg_path = default_dir.join("config.json");
    Ok(dowse::try_read_configured_storage_dir(&cfg_path)?.unwrap_or(default_dir))
}

/// 当前生效的索引目录（`<storage_dir>\index`），跟 CLI / MCP 共享同一套
/// `config.json` 严格防静默回退解析口径。
pub fn index_dir() -> Result<PathBuf> {
    dowse::try_resolve_index_dir(&default_storage_dir()?)
}

/// 严格从指定路径加载并解析 `AppConfig`：
/// - 文件不存在（`NotFound`）→ `Ok(None)`；
/// - 遇到瞬时共享读锁或并发半截读取时，做 `4 × 15ms` 短退避重试；
/// - 重试后仍失败 → 返回 `Err`。
fn try_load_from_path(path: &Path) -> Result<Option<AppConfig>> {
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..=CONFIG_READ_RETRIES {
        match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<AppConfig>(&bytes) {
                Ok(mut cfg) => {
                    cfg.ui_scale = normalize_ui_scale(cfg.ui_scale);
                    return Ok(Some(cfg));
                }
                Err(err) => {
                    last_err = Some(
                        anyhow::Error::new(err)
                            .context(format!("解析配置文件 JSON 失败: {}", path.display())),
                    );
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                last_err = Some(
                    anyhow::Error::new(err)
                        .context(format!("读取配置文件失败: {}", path.display())),
                );
            }
        }
        if attempt < CONFIG_READ_RETRIES {
            std::thread::sleep(CONFIG_READ_RETRY_DELAY);
        }
    }
    Err(last_err.expect("重试循环至少记录一次错误"))
}

/// 当完整 `AppConfig` 反序列化失败（例如用户手改某个非关键字段类型写错）但 JSON 对象仍合法时，
/// 尽力抢救其中已配置的 `storage_dir`，防止自定义索引路径退回系统盘。
fn salvage_storage_dir_from_path(path: &Path) -> Option<PathBuf> {
    dowse::try_read_configured_storage_dir(path).ok().flatten()
}

/// 加载指定路径的配置并返回 `(cfg, load_failed_existing)`：
/// 当文件存在但重试后仍读取/解析失败时，`load_failed_existing` 为 `true`，提醒 `ConfigState`
/// 在后续窗口移动/搜索历史等自动落盘前先复核原文件，绝不盲目用空默认配置覆盖抹掉 `storage_dir`。
fn load_with_status_from_path(path: &Path) -> (AppConfig, bool) {
    match try_load_from_path(path) {
        Ok(Some(cfg)) => (cfg, false),
        Ok(None) => (AppConfig::default(), false),
        Err(err) => {
            crate::logging::log_warn(
                "config",
                &format!(
                    "读取配置文件 {} 失败（已重试 {}×{}ms），暂用默认配置并保护磁盘已有 storage_dir: {err:#}",
                    path.display(),
                    CONFIG_READ_RETRIES,
                    CONFIG_READ_RETRY_DELAY.as_millis()
                ),
            );
            let fallback = AppConfig {
                storage_dir: salvage_storage_dir_from_path(path),
                ..AppConfig::default()
            };
            (fallback, true)
        }
    }
}

pub fn load() -> AppConfig {
    let Ok(path) = config_path() else {
        return AppConfig::default();
    };
    load_with_status_from_path(&path).0
}

/// 严格原子写配置：同目录唯一临时文件 `.config.json.tmp.<pid>.<seq>` + `write_all` +
/// `sync_all()` + 指数退避重试 `rename`。失败时清理临时文件并返回 `Err`，**绝不**回退到
/// 原地截断 `std::fs::write`（防止进程崩溃或锁冲突截断出 0 字节配置丢失 `storage_dir`）。
fn save_to_path(path: &Path, cfg: &AppConfig) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(cfg)?;
    let seq = CONFIG_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    {
        let mut file = std::fs::File::create(&tmp)
            .with_context(|| format!("创建配置临时文件失败: {}", tmp.display()))?;
        file.write_all(&bytes)
            .with_context(|| format!("写入配置临时文件失败: {}", tmp.display()))?;
        file.sync_all()
            .with_context(|| format!("刷新配置临时文件失败: {}", tmp.display()))?;
    }

    let mut delay = Duration::from_millis(25);
    let mut last_err = None;
    for _ in 0..5 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AlreadyExists
                ) || matches!(err.raw_os_error(), Some(5 | 32)) =>
            {
                last_err = Some(err);
                std::thread::sleep(delay);
                delay *= 2;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(err)
                    .with_context(|| format!("原子替换配置文件失败: {}", path.display()));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(last_err.expect("重试循环至少记录一次错误"))
        .with_context(|| format!("原子替换配置文件失败: {}", path.display()))
}

pub fn save(cfg: &AppConfig) -> Result<()> {
    let path = config_path()?;
    save_to_path(&path, cfg)
}

struct ConfigInner {
    cfg: AppConfig,
    /// 启动时配置文件存在但读取/解析失败；落盘前必须先重读恢复或拒绝盲目覆盖 `storage_dir`。
    load_failed_existing: bool,
}

/// 进程内的配置缓存，避免每次读写都打开文件。
pub struct ConfigState {
    inner: Mutex<ConfigInner>,
    custom_config_path: Option<PathBuf>,
}

impl Default for ConfigState {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigState {
    pub fn new() -> Self {
        let (cfg, load_failed_existing) = match config_path() {
            Ok(path) => load_with_status_from_path(&path),
            Err(_) => (AppConfig::default(), false),
        };
        Self {
            inner: Mutex::new(ConfigInner {
                cfg,
                load_failed_existing,
            }),
            custom_config_path: None,
        }
    }

    #[cfg(test)]
    fn from_path_for_test(path: PathBuf) -> Self {
        let (cfg, load_failed_existing) = load_with_status_from_path(&path);
        Self {
            inner: Mutex::new(ConfigInner {
                cfg,
                load_failed_existing,
            }),
            custom_config_path: Some(path),
        }
    }

    fn effective_path(&self) -> Result<PathBuf> {
        match &self.custom_config_path {
            Some(p) => Ok(p.clone()),
            None => config_path(),
        }
    }

    fn persist_locked(
        &self,
        guard: &mut ConfigInner,
        explicit_storage_override: bool,
    ) -> Result<()> {
        let path = self.effective_path()?;
        if guard.load_failed_existing {
            match try_load_from_path(&path) {
                Ok(Some(disk_cfg)) => {
                    if !explicit_storage_override && guard.cfg.storage_dir.is_none() {
                        guard.cfg.storage_dir = disk_cfg.storage_dir;
                    }
                    if guard.cfg.target_dir.is_none() {
                        guard.cfg.target_dir = disk_cfg.target_dir;
                    }
                    guard.load_failed_existing = false;
                }
                Ok(None) => {
                    guard.load_failed_existing = false;
                }
                Err(err) => {
                    if !explicit_storage_override {
                        if guard.cfg.storage_dir.is_none() {
                            guard.cfg.storage_dir = salvage_storage_dir_from_path(&path);
                        }
                        crate::logging::log_warn(
                            "config",
                            &format!(
                                "配置文件 {} 仍无法正常读取，拒绝用空默认配置覆盖写盘以保护已有 storage_dir: {err:#}",
                                path.display()
                            ),
                        );
                        bail!(
                            "配置文件 {} 读取失败，已中止覆盖写入以保护已有 storage_dir: {err}",
                            path.display()
                        );
                    }
                    guard.load_failed_existing = false;
                }
            }
        }
        if self.custom_config_path.is_some() {
            save_to_path(&path, &guard.cfg)
        } else {
            save(&guard.cfg)
        }
    }

    pub fn get(&self) -> AppConfig {
        self.inner
            .lock()
            .expect("config mutex poisoned")
            .cfg
            .clone()
    }

    pub fn set_target_dir(&self, dir: PathBuf) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.target_dir = Some(dir);
        self.persist_locked(&mut guard, false)
    }

    pub fn set_autostart_user_disabled(&self, disabled: bool) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.autostart_user_disabled = disabled;
        self.persist_locked(&mut guard, false)
    }

    /// 设置面板"改键"落盘：传入的是已经被 `Shortcut::from_str` 验证过能解析
    /// 的字符串（见 `commands::set_hotkey` 里先解析、注册成功才写这里），
    /// 所以这层不再重复校验格式。
    pub fn set_hotkey(&self, hotkey: String) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.hotkey = hotkey;
        self.persist_locked(&mut guard, false)
    }

    /// 设置面板"界面语言"落盘。取值合法性（auto/zh/en）由 `commands::set_lang`
    /// 把关，这层只管持久化。
    pub fn set_lang(&self, lang: String) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.lang = lang;
        self.persist_locked(&mut guard, false)
    }

    /// 设置面板"外观主题"落盘（auto / light / dark），前端同时实时热切换。
    pub fn set_theme(&self, theme: String) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.theme = theme;
        self.persist_locked(&mut guard, false)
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
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.storage_dir = normalized;
        self.persist_locked(&mut guard, true)
    }

    /// 持久化用户拖拽调整后的窗口逻辑尺寸（小于最小尺寸时拒绝写入，相同尺寸不重复落盘）。
    pub fn set_window_size(&self, width: u32, height: u32) -> Result<()> {
        let clamped = (
            width.max(crate::window_fx::MIN_WINDOW_WIDTH),
            height.max(crate::window_fx::MIN_WINDOW_HEIGHT),
        );
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        if guard.cfg.window_size == Some(clamped) {
            return Ok(());
        }
        guard.cfg.window_size = Some(clamped);
        self.persist_locked(&mut guard, false)
    }

    /// 持久化用户拖动后的窗口物理像素坐标（`None` 表示重置回默认居中偏上位置）。
    pub fn set_window_position(&self, position: Option<(i32, i32)>) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        if guard.cfg.window_position == position {
            return Ok(());
        }
        guard.cfg.window_position = position;
        self.persist_locked(&mut guard, false)
    }

    /// 持久化图钉常驻开关状态（相同值不重复落盘）。
    pub fn set_pinned(&self, pinned: bool) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        if guard.cfg.pinned == pinned {
            return Ok(());
        }
        guard.cfg.pinned = pinned;
        self.persist_locked(&mut guard, false)
    }

    /// 持久化规范化后的最近搜索历史（最新在前，相同列表不重复落盘）。
    pub fn set_search_history(&self, entries: Vec<String>) -> Result<Vec<String>> {
        let normalized = normalize_search_history(entries);
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        if guard.cfg.search_history == normalized {
            return Ok(normalized);
        }
        guard.cfg.search_history = normalized.clone();
        self.persist_locked(&mut guard, false)?;
        Ok(normalized)
    }

    /// 持久化行号跳转编辑器选择；当显式传入 `custom_path` 时一并更新自定义程序路径，
    /// 切换回其它选项时不清空已记忆的 `custom_line_editor_path`。
    pub fn set_line_editor(&self, line_editor: String, custom_path: Option<PathBuf>) -> Result<()> {
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        guard.cfg.line_editor = line_editor;
        if let Some(path) = custom_path {
            guard.cfg.custom_line_editor_path = (!path.as_os_str().is_empty()).then_some(path);
        }
        self.persist_locked(&mut guard, false)
    }

    /// 持久化界面缩放比例（Issue #120），规范化到 0.8–1.5，相同值不重复落盘。
    pub fn set_ui_scale(&self, scale: f64) -> Result<f64> {
        let normalized = normalize_ui_scale(scale);
        let mut guard = self.inner.lock().expect("config mutex poisoned");
        if (guard.cfg.ui_scale - normalized).abs() < 1e-6 {
            return Ok(normalized);
        }
        guard.cfg.ui_scale = normalized;
        self.persist_locked(&mut guard, false)?;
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

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("dowse-cfg-test-{tag}-{}-{n}", std::process::id()));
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
    fn atomic_save_cleans_up_temp_file_on_error_without_truncating_fallback() {
        let tmp = TempDir::new("atomic-save");
        let cfg_path = tmp.0.join("config.json");
        let cfg = AppConfig {
            storage_dir: Some(PathBuf::from(r"D:\DowseStorage")),
            pinned: true,
            ..AppConfig::default()
        };
        save_to_path(&cfg_path, &cfg).unwrap();

        let loaded = try_load_from_path(&cfg_path).unwrap().unwrap();
        assert_eq!(loaded.storage_dir, Some(PathBuf::from(r"D:\DowseStorage")));
        assert!(loaded.pinned);

        // 当目标路径被同名目录占用时，rename 必然失败：必须清理 `.config.json.tmp.*` 并返回 Err。
        let blocked_dir = tmp.0.join("blocked-dir");
        std::fs::create_dir_all(&blocked_dir).unwrap();
        assert!(save_to_path(&blocked_dir, &cfg).is_err());

        let leftovers: Vec<_> = std::fs::read_dir(&tmp.0)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary atomic files must be cleaned up: {leftovers:?}"
        );
    }

    #[test]
    fn degraded_load_refuses_to_overwrite_existing_corrupt_config_and_recovers_storage_dir() {
        let tmp = TempDir::new("protect-storage");
        let cfg_path = tmp.0.join("config.json");

        // 1) 文件损坏（半截 JSON）时：ConfigState 启动降级为内存默认态，且后续窗口移动等自动保存
        //    必须拒绝把空默认配置覆盖写回磁盘。
        let truncated_raw = b"{\"storage_dir\":\"D:\\\\CustomIndex\",\"hotkey\":";
        std::fs::write(&cfg_path, truncated_raw).unwrap();

        let state = ConfigState::from_path_for_test(cfg_path.clone());
        assert!(state.set_pinned(true).is_err());
        assert_eq!(
            std::fs::read(&cfg_path).unwrap(),
            truncated_raw,
            "corrupted existing config.json must not be clobbered by empty defaults"
        );

        // 2) 若系瞬时写锁/半截写恢复为完整 JSON，后续保存应自动合并保留磁盘原有的 storage_dir。
        let recovered = AppConfig {
            storage_dir: Some(PathBuf::from(r"D:\CustomIndex")),
            ..AppConfig::default()
        };
        save_to_path(&cfg_path, &recovered).unwrap();

        state.set_window_position(Some((320, 180))).unwrap();
        let after = try_load_from_path(&cfg_path).unwrap().unwrap();
        assert_eq!(after.storage_dir, Some(PathBuf::from(r"D:\CustomIndex")));
        assert_eq!(after.window_position, Some((320, 180)));
    }
}
