use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::config::AppConfig;

const EDITOR_DETECT_CACHE_TTL: Duration = Duration::from_secs(30);

type EditorDetectCache = Mutex<Option<(Instant, Vec<DetectedEditor>)>>;

static DETECTED_EDITORS_CACHE: OnceLock<EditorDetectCache> = OnceLock::new();

/// 不同编辑器 / IDE 跳转到指定 1-based 行号的命令行传参约定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchStyle {
    /// VS Code 家族：`--goto "<path>:<line>"`（VS Code / Antigravity IDE / Cursor / Windsurf / Trae）。
    VsCodeGoto,
    /// 直接传 `"<path>:<line>"`（Zed / Sublime Text）。
    PathColonLine,
    /// Notepad++：`"-n<line>" "<path>"`。
    NotepadPlusPlus,
    /// JetBrains 家族：`"--line" "<line>" "<path>"`（IDEA / PyCharm / GoLand / WebStorm / RustRover / CLion）。
    JetBrainsLine,
    /// `+line` 约定：`"+<line>" "<path>"`（Vim / Neovim / gVim）。
    PlusLine,
    /// 通用自定义程序（未知 CLI 约定）：仅传入 `"<path>"`，避免把 `:line` 当作文件名导致打开失败。
    PlainFile,
}

/// 本机探测到或用户自定义的行号跳转编辑器实例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedEditor {
    /// 稳定标识（如 `"vscode"` / `"antigravity-ide"` / `"cursor"` / `"custom"`）。
    pub id: String,
    /// 展示在设置下拉框及预览区胶囊上的简短名称。
    pub name: String,
    /// 可执行文件路径（优先取 GUI `.exe`，仅在便携环境退回 `.cmd`）。
    pub binary: PathBuf,
    /// 行号定位命令行风格。
    pub style: LaunchStyle,
}

/// 根据当前配置与本机探测结果算出的编辑器解析快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEditorState {
    /// 当前生效的模式 ID（`"auto"` / `"system"` / `"custom"` 或具体预设 ID）。
    pub selected: String,
    /// 已保存的自定义可执行文件路径。
    pub custom_path: Option<PathBuf>,
    /// 当前实际用于直达行号的编辑器；`"system"` 或所选程序缺失时为 `None`。
    pub active: Option<DetectedEditor>,
    /// 用户显式选中的预设或 `"custom"` 路径当前是否不可用。
    pub selected_missing: bool,
    /// 本机自动探测到的所有可用内建编辑器（去重、按默认优先级排序）。
    pub detected: Vec<DetectedEditor>,
}

struct BuiltinPreset {
    id: &'static str,
    name: &'static str,
}

const BUILTIN_PRESETS: &[BuiltinPreset] = &[
    BuiltinPreset {
        id: "vscode",
        name: "VS Code",
    },
    BuiltinPreset {
        id: "antigravity-ide",
        name: "Antigravity IDE",
    },
    BuiltinPreset {
        id: "cursor",
        name: "Cursor",
    },
    BuiltinPreset {
        id: "windsurf",
        name: "Windsurf",
    },
    BuiltinPreset {
        id: "trae",
        name: "Trae",
    },
    BuiltinPreset {
        id: "zed",
        name: "Zed",
    },
    BuiltinPreset {
        id: "sublime",
        name: "Sublime Text",
    },
    BuiltinPreset {
        id: "notepadpp",
        name: "Notepad++",
    },
    BuiltinPreset {
        id: "idea",
        name: "IntelliJ IDEA",
    },
    BuiltinPreset {
        id: "pycharm",
        name: "PyCharm",
    },
    BuiltinPreset {
        id: "goland",
        name: "GoLand",
    },
    BuiltinPreset {
        id: "webstorm",
        name: "WebStorm",
    },
    BuiltinPreset {
        id: "rustrover",
        name: "RustRover",
    },
    BuiltinPreset {
        id: "clion",
        name: "CLion",
    },
];

/// 判断配置取值是否是受支持的选择（`"auto"` / `"system"` / `"custom"` / 内建预设 ID）。
pub fn is_valid_editor_choice(id: &str) -> bool {
    matches!(id, "auto" | "system" | "custom") || preset_display_name(id).is_some()
}

/// 若 `id` 是内建预设 ID，返回其人类可读展示名称。
pub fn preset_display_name(id: &str) -> Option<&'static str> {
    BUILTIN_PRESETS
        .iter()
        .find(|preset| preset.id == id)
        .map(|preset| preset.name)
}

/// 组装传给 `--goto` 的 `"clean_path:line"` 目标（先剥除 Windows `\\?\` 前缀，避免编辑器解析冒号错位）。
pub fn format_goto_target(raw_path: &str, line: usize) -> String {
    let clean = dowse::display_path(raw_path);
    format!("{clean}:{}", line.max(1))
}

/// 根据编辑器 CLI 风格构造启动参数列表（全参数数组传递，零 shell 拼接注入面）。
pub fn build_launch_args(style: LaunchStyle, raw_path: &str, line: usize) -> Vec<String> {
    let line_num = line.max(1);
    match style {
        LaunchStyle::VsCodeGoto => vec!["--goto".to_string(), format_goto_target(raw_path, line)],
        LaunchStyle::PathColonLine => vec![format_goto_target(raw_path, line)],
        LaunchStyle::NotepadPlusPlus => {
            vec![format!("-n{line_num}"), dowse::display_path(raw_path)]
        }
        LaunchStyle::JetBrainsLine => {
            vec![
                "--line".to_string(),
                line_num.to_string(),
                dowse::display_path(raw_path),
            ]
        }
        LaunchStyle::PlusLine => vec![format!("+{line_num}"), dowse::display_path(raw_path)],
        LaunchStyle::PlainFile => vec![dowse::display_path(raw_path)],
    }
}

impl DetectedEditor {
    fn spawn_with_style(
        &self,
        style: LaunchStyle,
        raw_path: &str,
        line: usize,
    ) -> Result<(), String> {
        use std::process::Stdio;
        let args = build_launch_args(style, raw_path, line);
        let mut cmd = std::process::Command::new(&self.binary);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    /// 启动编辑器并按约定跳转到指定 1-based 行号（无控制台黑框闪烁，同时屏蔽子进程 stdio
    /// 防止编辑器/Electron 日志混入 dowse 日志）。
    pub fn open_at_line(&self, raw_path: &str, line: usize) -> Result<(), String> {
        self.spawn_with_style(self.style, raw_path, line)
    }

    /// 以纯文件模式在当前编辑器中打开目标文件（不带 `:line`，供无行号时安全查看高危脚本源码）。
    pub fn open_plain_file(&self, raw_path: &str) -> Result<(), String> {
        self.spawn_with_style(LaunchStyle::PlainFile, raw_path, 1)
    }
}

/// 根据用户选择的自定义可执行文件路径，推断其命令行行号定位风格与友好展示名。
pub fn infer_launch_style_and_name(path: &Path) -> (LaunchStyle, String) {
    let raw_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Custom".to_string());
    let lower = raw_stem.trim().to_ascii_lowercase();
    match lower.as_str() {
        "code" => (LaunchStyle::VsCodeGoto, "VS Code".to_string()),
        "code-insiders" | "code - insiders" => {
            (LaunchStyle::VsCodeGoto, "VS Code Insiders".to_string())
        }
        "cursor" => (LaunchStyle::VsCodeGoto, "Cursor".to_string()),
        "antigravity ide" | "antigravity-ide" => {
            (LaunchStyle::VsCodeGoto, "Antigravity IDE".to_string())
        }
        "windsurf" => (LaunchStyle::VsCodeGoto, "Windsurf".to_string()),
        "trae" => (LaunchStyle::VsCodeGoto, "Trae".to_string()),
        "vscodium" | "codium" => (LaunchStyle::VsCodeGoto, "VSCodium".to_string()),
        "kiro" => (LaunchStyle::VsCodeGoto, "Kiro".to_string()),
        "zed" => (LaunchStyle::PathColonLine, "Zed".to_string()),
        "sublime_text" | "subl" => (LaunchStyle::PathColonLine, "Sublime Text".to_string()),
        "notepad++" => (LaunchStyle::NotepadPlusPlus, "Notepad++".to_string()),
        "idea" | "idea64" => (LaunchStyle::JetBrainsLine, "IntelliJ IDEA".to_string()),
        "pycharm" | "pycharm64" => (LaunchStyle::JetBrainsLine, "PyCharm".to_string()),
        "goland" | "goland64" => (LaunchStyle::JetBrainsLine, "GoLand".to_string()),
        "webstorm" | "webstorm64" => (LaunchStyle::JetBrainsLine, "WebStorm".to_string()),
        "rustrover" | "rustrover64" => (LaunchStyle::JetBrainsLine, "RustRover".to_string()),
        "clion" | "clion64" => (LaunchStyle::JetBrainsLine, "CLion".to_string()),
        "phpstorm" | "phpstorm64" => (LaunchStyle::JetBrainsLine, "PhpStorm".to_string()),
        "rider" | "rider64" => (LaunchStyle::JetBrainsLine, "Rider".to_string()),
        "datagrip" | "datagrip64" => (LaunchStyle::JetBrainsLine, "DataGrip".to_string()),
        "rubymine" | "rubymine64" => (LaunchStyle::JetBrainsLine, "RubyMine".to_string()),
        "gvim" | "nvim-qt" | "vim" | "nvim" => (LaunchStyle::PlusLine, raw_stem),
        _ => (LaunchStyle::PlainFile, raw_stem),
    }
}

/// 当用户选择了 `.cmd` / `.bat` 包装器（如 `code.cmd`、`cursor.cmd`、`pycharm.bat`）时，
/// 优先在同级目录或利用 `find_exe_upwards` 向上解析对应的底层 GUI `.exe`（`Code.exe` / `Cursor.exe`），
/// 规避 Rust `Command` 对批处理参数特殊字符（括号、空格、`&` 等路径）的拒绝报错。
fn resolve_custom_editor_binary(path: &Path) -> PathBuf {
    let is_batch_wrapper = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if !is_batch_wrapper {
        return path.to_path_buf();
    }
    let Some(dir) = path.parent() else {
        return path.to_path_buf();
    };
    let raw_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lower = raw_stem.trim().to_ascii_lowercase();
    let known_candidates: &[&str] = match lower.as_str() {
        "code" => &["Code.exe"],
        "code-insiders" | "code - insiders" => &["Code - Insiders.exe"],
        "cursor" => &["Cursor.exe"],
        "antigravity ide" | "antigravity-ide" => &["Antigravity IDE.exe"],
        "windsurf" => &["Windsurf.exe"],
        "trae" => &["Trae.exe"],
        "vscodium" | "codium" => &["VSCodium.exe"],
        "kiro" => &["Kiro.exe"],
        "zed" => &["Zed.exe", "zed.exe"],
        "sublime_text" | "subl" => &["sublime_text.exe", "subl.exe"],
        "notepad++" => &["notepad++.exe"],
        "idea" | "idea64" => &["idea64.exe", "idea.exe"],
        "pycharm" | "pycharm64" => &["pycharm64.exe", "pycharm.exe"],
        "goland" | "goland64" => &["goland64.exe", "goland.exe"],
        "webstorm" | "webstorm64" => &["webstorm64.exe", "webstorm.exe"],
        "rustrover" | "rustrover64" => &["rustrover64.exe", "rustrover.exe"],
        "clion" | "clion64" => &["clion64.exe", "clion.exe"],
        "phpstorm" | "phpstorm64" => &["phpstorm64.exe", "phpstorm.exe"],
        "rider" | "rider64" => &["rider64.exe", "rider.exe"],
        "datagrip" | "datagrip64" => &["datagrip64.exe", "datagrip.exe"],
        "rubymine" | "rubymine64" => &["rubymine64.exe", "rubymine.exe"],
        _ => &[],
    };
    for &exe_name in known_candidates {
        let same_dir = dir.join(exe_name);
        if same_dir.is_file() {
            return same_dir;
        }
        if let Some(upwards) = find_exe_upwards(dir, exe_name, 3) {
            return upwards;
        }
    }
    if !raw_stem.trim().is_empty() {
        let fallback_exe = format!("{}.exe", raw_stem.trim());
        let same_dir = dir.join(&fallback_exe);
        if same_dir.is_file() {
            return same_dir;
        }
        if let Some(upwards) = find_exe_upwards(dir, &fallback_exe, 3) {
            return upwards;
        }
    }
    path.to_path_buf()
}

/// 将用户自定义的编辑器可执行文件路径包装为 `DetectedEditor`。
pub fn infer_custom_editor(path: &Path) -> DetectedEditor {
    let (style, name) = infer_launch_style_and_name(path);
    let binary = resolve_custom_editor_binary(path);
    DetectedEditor {
        id: "custom".to_string(),
        name,
        binary,
        style,
    }
}

/// 清空进程内编辑器探测缓存（例如用户在设置面板刚刚切换了编辑器预设时强制刷新一次）。
pub fn invalidate_detected_editors_cache() {
    if let Some(cache) = DETECTED_EDITORS_CACHE.get() {
        *cache.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

fn get_or_probe_editors_cached(
    cache: &EditorDetectCache,
    ttl: Duration,
    now: Instant,
    probe: impl FnOnce() -> Vec<DetectedEditor>,
) -> Vec<DetectedEditor> {
    if let Some((cached_at, editors)) = cache.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
        && now.saturating_duration_since(*cached_at) < ttl
    {
        return editors.clone();
    }
    let probed = probe();
    *cache.lock().unwrap_or_else(|p| p.into_inner()) = Some((now, probed.clone()));
    probed
}

/// 零子进程探测本机所有已安装的受支持编辑器/IDE（带 30s 进程内 TTL 缓存，避免高频全扫 `PATH`）。
pub fn detect_available_editors() -> Vec<DetectedEditor> {
    let cache = DETECTED_EDITORS_CACHE.get_or_init(|| Mutex::new(None));
    get_or_probe_editors_cached(
        cache,
        EDITOR_DETECT_CACHE_TTL,
        Instant::now(),
        detect_available_editors_uncached,
    )
}

fn detect_available_editors_uncached() -> Vec<DetectedEditor> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|val| std::env::split_paths(&val).collect())
        .unwrap_or_default();

    probe_all_editors(
        local_app_data.as_deref(),
        program_files.as_deref(),
        program_files_x86.as_deref(),
        &path_dirs,
    )
}

/// 结合用户配置与本机探测列表，计算当前活跃编辑器及下拉框所需状态。
pub fn resolve_editor_state_with(
    cfg: &AppConfig,
    detected: Vec<DetectedEditor>,
) -> ResolvedEditorState {
    let raw_selected = cfg.line_editor.trim();
    let selected = if is_valid_editor_choice(raw_selected) {
        raw_selected.to_string()
    } else {
        "auto".to_string()
    };
    let custom_path = cfg
        .custom_line_editor_path
        .clone()
        .filter(|p| !p.as_os_str().is_empty());

    let (active, selected_missing) = match selected.as_str() {
        "auto" => (detected.first().cloned(), false),
        "system" => (None, false),
        "custom" => match custom_path.as_deref().filter(|p| p.is_file()) {
            Some(path) => (Some(infer_custom_editor(path)), false),
            None => (None, true),
        },
        preset_id => match detected.iter().find(|ed| ed.id == preset_id).cloned() {
            Some(editor) => (Some(editor), false),
            None => (None, true),
        },
    };

    ResolvedEditorState {
        selected,
        custom_path,
        active,
        selected_missing,
        detected,
    }
}

/// 读取当前配置并探测本机编辑器，返回完整解析态。
pub fn resolve_editor_state(cfg: &AppConfig) -> ResolvedEditorState {
    resolve_editor_state_with(cfg, detect_available_editors())
}

/// 便捷方法：直接返回当前应该用于直达行号的活跃编辑器。
pub fn resolve_active_editor(cfg: &AppConfig) -> Option<DetectedEditor> {
    resolve_editor_state(cfg).active
}

fn find_exe_upwards(dir: &Path, exe_name: &str, max_levels: usize) -> Option<PathBuf> {
    let mut cur = dir.parent();
    for _ in 0..max_levels {
        let parent = cur?;
        let candidate = parent.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = parent.parent();
    }
    None
}

fn resolve_vscode_family_in_dir(
    dir: &Path,
    gui_exe: &str,
    cmd_wrapper: &str,
    unix_bin: &str,
) -> Option<PathBuf> {
    let exe = dir.join(gui_exe);
    if exe.is_file() {
        return Some(exe);
    }
    let cmd = dir.join(cmd_wrapper);
    if cmd.is_file() {
        // Windows 常见布局：`<Root>\bin\xxx.cmd` 向上 1 级或 `<Root>\resources\app\bin\xxx.cmd` 向上 3 级即 GUI `.exe`。
        if let Some(gui) = find_exe_upwards(dir, gui_exe, 3) {
            return Some(gui);
        }
        return Some(cmd);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let bin = dir.join(unix_bin);
        if bin.is_file() {
            return Some(bin);
        }
    }
    #[cfg(target_os = "windows")]
    let _ = unix_bin;
    None
}

fn resolve_first_file_in_dir(dir: &Path, candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
}

fn collect_sorted_subdirs(parent: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|res| res.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    // 倒序排列，版本号目录（如 PyCharm 2025.2.1.1 vs PyCharm 2024.3）优先命中较新版本。
    dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    dirs
}

fn push_unique(out: &mut Vec<DetectedEditor>, seen: &mut HashSet<String>, editor: DetectedEditor) {
    if seen.insert(editor.id.clone()) {
        out.push(editor);
    }
}

fn probe_vscode_family(
    dirs: &[PathBuf],
    id: &str,
    name: &str,
    gui_exe: &str,
    cmd_wrapper: &str,
    unix_bin: &str,
) -> Option<DetectedEditor> {
    for dir in dirs {
        if let Some(binary) = resolve_vscode_family_in_dir(dir, gui_exe, cmd_wrapper, unix_bin) {
            return Some(DetectedEditor {
                id: id.to_string(),
                name: name.to_string(),
                binary,
                style: LaunchStyle::VsCodeGoto,
            });
        }
    }
    None
}

fn probe_simple_binary(
    dirs: &[PathBuf],
    id: &str,
    name: &str,
    style: LaunchStyle,
    candidates: &[&str],
) -> Option<DetectedEditor> {
    for dir in dirs {
        if let Some(binary) = resolve_first_file_in_dir(dir, candidates) {
            return Some(DetectedEditor {
                id: id.to_string(),
                name: name.to_string(),
                binary,
                style,
            });
        }
    }
    None
}

/// 从给定环境变量目录切片零子进程探测全部可用编辑器（供生产与单元测试复用）。
pub fn probe_all_editors(
    local_app_data: Option<&Path>,
    program_files: Option<&Path>,
    program_files_x86: Option<&Path>,
    path_dirs: &[PathBuf],
) -> Vec<DetectedEditor> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // 1. VS Code
    let mut vscode_dirs = Vec::new();
    if let Some(local) = local_app_data {
        let root = local.join("Programs").join("Microsoft VS Code");
        vscode_dirs.push(root.clone());
        vscode_dirs.push(root.join("bin"));
    }
    for pf in [program_files, program_files_x86].into_iter().flatten() {
        let root = pf.join("Microsoft VS Code");
        vscode_dirs.push(root.clone());
        vscode_dirs.push(root.join("bin"));
    }
    vscode_dirs.extend(path_dirs.iter().cloned());
    if let Some(ed) = probe_vscode_family(
        &vscode_dirs,
        "vscode",
        "VS Code",
        "Code.exe",
        "code.cmd",
        "code",
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 2. Antigravity IDE（刻意只匹配 `Antigravity IDE.exe` / `antigravity-ide.cmd`，避免误匹配普通桌面版）
    let mut agy_dirs = Vec::new();
    if let Some(local) = local_app_data {
        let root = local.join("Programs").join("Antigravity IDE");
        agy_dirs.push(root.clone());
        agy_dirs.push(root.join("bin"));
    }
    if let Some(pf) = program_files {
        let root = pf.join("Antigravity IDE");
        agy_dirs.push(root.clone());
        agy_dirs.push(root.join("bin"));
    }
    agy_dirs.extend(path_dirs.iter().cloned());
    if let Some(ed) = probe_vscode_family(
        &agy_dirs,
        "antigravity-ide",
        "Antigravity IDE",
        "Antigravity IDE.exe",
        "antigravity-ide.cmd",
        "antigravity-ide",
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 3. Cursor
    let mut cursor_dirs = Vec::new();
    if let Some(local) = local_app_data {
        let root = local.join("Programs").join("cursor");
        cursor_dirs.push(root.clone());
        cursor_dirs.push(root.join("resources").join("app").join("bin"));
    }
    if let Some(pf) = program_files {
        cursor_dirs.push(pf.join("cursor"));
        cursor_dirs.push(pf.join("Cursor"));
    }
    cursor_dirs.extend(path_dirs.iter().cloned());
    if let Some(ed) = probe_vscode_family(
        &cursor_dirs,
        "cursor",
        "Cursor",
        "Cursor.exe",
        "cursor.cmd",
        "cursor",
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 4. Windsurf
    let mut windsurf_dirs = Vec::new();
    if let Some(local) = local_app_data {
        let root = local.join("Programs").join("Windsurf");
        windsurf_dirs.push(root.clone());
        windsurf_dirs.push(root.join("bin"));
    }
    if let Some(pf) = program_files {
        let root = pf.join("Windsurf");
        windsurf_dirs.push(root.clone());
        windsurf_dirs.push(root.join("bin"));
    }
    windsurf_dirs.extend(path_dirs.iter().cloned());
    if let Some(ed) = probe_vscode_family(
        &windsurf_dirs,
        "windsurf",
        "Windsurf",
        "Windsurf.exe",
        "windsurf.cmd",
        "windsurf",
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 5. Trae
    let mut trae_dirs = Vec::new();
    if let Some(local) = local_app_data {
        let root = local.join("Programs").join("Trae");
        trae_dirs.push(root.clone());
        trae_dirs.push(root.join("bin"));
    }
    if let Some(pf) = program_files {
        let root = pf.join("Trae");
        trae_dirs.push(root.clone());
        trae_dirs.push(root.join("bin"));
    }
    trae_dirs.extend(path_dirs.iter().cloned());
    if let Some(ed) =
        probe_vscode_family(&trae_dirs, "trae", "Trae", "Trae.exe", "trae.cmd", "trae")
    {
        push_unique(&mut out, &mut seen, ed);
    }

    // 6. Zed
    let mut zed_dirs = Vec::new();
    if let Some(local) = local_app_data {
        zed_dirs.push(local.join("Programs").join("Zed"));
    }
    if let Some(pf) = program_files {
        zed_dirs.push(pf.join("Zed"));
    }
    zed_dirs.extend(path_dirs.iter().cloned());
    #[cfg(target_os = "windows")]
    let zed_bins: &[&str] = &["Zed.exe", "zed.exe"];
    #[cfg(not(target_os = "windows"))]
    let zed_bins: &[&str] = &["zed"];
    if let Some(ed) = probe_simple_binary(
        &zed_dirs,
        "zed",
        "Zed",
        LaunchStyle::PathColonLine,
        zed_bins,
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 7. Sublime Text
    let mut sublime_dirs = Vec::new();
    for pf in [program_files, program_files_x86].into_iter().flatten() {
        sublime_dirs.push(pf.join("Sublime Text"));
        sublime_dirs.push(pf.join("Sublime Text 3"));
    }
    sublime_dirs.extend(path_dirs.iter().cloned());
    #[cfg(target_os = "windows")]
    let sublime_bins: &[&str] = &["sublime_text.exe", "subl.exe"];
    #[cfg(not(target_os = "windows"))]
    let sublime_bins: &[&str] = &["subl", "sublime_text"];
    if let Some(ed) = probe_simple_binary(
        &sublime_dirs,
        "sublime",
        "Sublime Text",
        LaunchStyle::PathColonLine,
        sublime_bins,
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 8. Notepad++
    let mut npp_dirs = Vec::new();
    for pf in [program_files, program_files_x86].into_iter().flatten() {
        npp_dirs.push(pf.join("Notepad++"));
    }
    npp_dirs.extend(path_dirs.iter().cloned());
    if let Some(ed) = probe_simple_binary(
        &npp_dirs,
        "notepadpp",
        "Notepad++",
        LaunchStyle::NotepadPlusPlus,
        &["notepad++.exe"],
    ) {
        push_unique(&mut out, &mut seen, ed);
    }

    // 9. JetBrains IDEs：扫描 %ProgramFiles%\JetBrains\* 与 %LOCALAPPDATA%\Programs\* 一级子目录及其 bin/ + PATH
    let mut jb_dirs = Vec::new();
    for pf in [program_files, program_files_x86].into_iter().flatten() {
        for sub in collect_sorted_subdirs(&pf.join("JetBrains")) {
            jb_dirs.push(sub.join("bin"));
            jb_dirs.push(sub);
        }
    }
    if let Some(local) = local_app_data {
        for sub in collect_sorted_subdirs(&local.join("Programs")) {
            jb_dirs.push(sub.join("bin"));
            jb_dirs.push(sub);
        }
    }
    jb_dirs.extend(path_dirs.iter().cloned());

    let jb_specs: &[(&str, &str, &[&str])] = &[
        ("idea", "IntelliJ IDEA", &["idea64.exe", "idea.exe"]),
        ("pycharm", "PyCharm", &["pycharm64.exe", "pycharm.exe"]),
        ("goland", "GoLand", &["goland64.exe", "goland.exe"]),
        ("webstorm", "WebStorm", &["webstorm64.exe", "webstorm.exe"]),
        (
            "rustrover",
            "RustRover",
            &["rustrover64.exe", "rustrover.exe"],
        ),
        ("clion", "CLion", &["clion64.exe", "clion.exe"]),
    ];
    for &(id, name, bins) in jb_specs {
        if let Some(ed) = probe_simple_binary(&jb_dirs, id, name, LaunchStyle::JetBrainsLine, bins)
        {
            push_unique(&mut out, &mut seen, ed);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct ScopedTempDir(PathBuf);

    impl ScopedTempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dowse-editor-test-{tag}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for ScopedTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn format_goto_target_strips_windows_verbatim_prefix() {
        assert_eq!(
            format_goto_target(r"\\?\D:\code\dowse\src\searcher.rs", 384),
            r"D:\code\dowse\src\searcher.rs:384"
        );
        assert_eq!(
            format_goto_target(r"\\?\UNC\srv\repo\main.rs", 1),
            r"\\srv\repo\main.rs:1"
        );
    }

    #[test]
    fn build_launch_args_formats_each_editor_family() {
        let raw = r"\\?\D:\code\dowse\src\lib.rs";
        assert_eq!(
            build_launch_args(LaunchStyle::VsCodeGoto, raw, 42),
            vec!["--goto", r"D:\code\dowse\src\lib.rs:42"]
        );
        assert_eq!(
            build_launch_args(LaunchStyle::PathColonLine, raw, 0),
            vec![r"D:\code\dowse\src\lib.rs:1"]
        );
        assert_eq!(
            build_launch_args(LaunchStyle::NotepadPlusPlus, raw, 7),
            vec!["-n7", r"D:\code\dowse\src\lib.rs"]
        );
        assert_eq!(
            build_launch_args(LaunchStyle::JetBrainsLine, raw, 19),
            vec!["--line", "19", r"D:\code\dowse\src\lib.rs"]
        );
        assert_eq!(
            build_launch_args(LaunchStyle::PlusLine, raw, 5),
            vec!["+5", r"D:\code\dowse\src\lib.rs"]
        );
        assert_eq!(
            build_launch_args(LaunchStyle::PlainFile, raw, 88),
            vec![r"D:\code\dowse\src\lib.rs"]
        );
    }

    #[test]
    fn probe_all_editors_detects_supported_ides_and_skips_plain_antigravity() {
        let tmp = ScopedTempDir::new("all");
        let local = tmp.path().join("local");
        let pf = tmp.path().join("pf");

        assert!(probe_all_editors(Some(&local), Some(&pf), None, &[]).is_empty());

        // VS Code via PATH cmd wrapper resolving up to GUI Code.exe
        let vscode_root = tmp.path().join("CustomVSCode");
        let vscode_bin = vscode_root.join("bin");
        std::fs::create_dir_all(&vscode_bin).unwrap();
        let vscode_exe = vscode_root.join("Code.exe");
        std::fs::write(&vscode_exe, b"stub").unwrap();
        std::fs::write(vscode_bin.join("code.cmd"), b"stub").unwrap();

        // Plain Antigravity app (must NOT false-match Antigravity IDE)
        let plain_agy = local.join("Programs").join("Antigravity");
        std::fs::create_dir_all(&plain_agy).unwrap();
        std::fs::write(plain_agy.join("Antigravity.exe"), b"stub").unwrap();

        // Antigravity IDE
        let agy_ide_dir = local.join("Programs").join("Antigravity IDE");
        std::fs::create_dir_all(&agy_ide_dir).unwrap();
        let agy_ide_exe = agy_ide_dir.join("Antigravity IDE.exe");
        std::fs::write(&agy_ide_exe, b"stub").unwrap();

        // Cursor
        let cursor_dir = local.join("Programs").join("cursor");
        std::fs::create_dir_all(&cursor_dir).unwrap();
        let cursor_exe = cursor_dir.join("Cursor.exe");
        std::fs::write(&cursor_exe, b"stub").unwrap();

        // Notepad++
        let npp_dir = pf.join("Notepad++");
        std::fs::create_dir_all(&npp_dir).unwrap();
        let npp_exe = npp_dir.join("notepad++.exe");
        std::fs::write(&npp_exe, b"stub").unwrap();

        // JetBrains versioned PyCharm
        let pycharm_bin = pf.join("JetBrains").join("PyCharm 2025.2.1.1").join("bin");
        std::fs::create_dir_all(&pycharm_bin).unwrap();
        let pycharm_exe = pycharm_bin.join("pycharm64.exe");
        std::fs::write(&pycharm_exe, b"stub").unwrap();

        let found = probe_all_editors(Some(&local), Some(&pf), None, &[vscode_bin]);
        let ids: Vec<&str> = found.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "vscode",
                "antigravity-ide",
                "cursor",
                "notepadpp",
                "pycharm"
            ]
        );
        assert_eq!(found[0].binary, vscode_exe);
        assert_eq!(found[1].binary, agy_ide_exe);
        assert_eq!(found[2].binary, cursor_exe);
        assert_eq!(found[3].binary, npp_exe);
        assert_eq!(found[4].binary, pycharm_exe);
    }

    #[test]
    fn infer_custom_editor_recognizes_known_ides_and_plain_apps() {
        let npp = infer_custom_editor(Path::new(r"C:\Tools\notepad++.exe"));
        assert_eq!(npp.id, "custom");
        assert_eq!(npp.name, "Notepad++");
        assert_eq!(npp.style, LaunchStyle::NotepadPlusPlus);

        let pycharm = infer_custom_editor(Path::new(r"C:\JetBrains\bin\pycharm64.exe"));
        assert_eq!(pycharm.name, "PyCharm");
        assert_eq!(pycharm.style, LaunchStyle::JetBrainsLine);

        let agy = infer_custom_editor(Path::new(
            r"C:\Programs\Antigravity IDE\Antigravity IDE.exe",
        ));
        assert_eq!(agy.name, "Antigravity IDE");
        assert_eq!(agy.style, LaunchStyle::VsCodeGoto);

        let typora = infer_custom_editor(Path::new(r"C:\Program Files\Typora\Typora.exe"));
        assert_eq!(typora.name, "Typora");
        assert_eq!(typora.style, LaunchStyle::PlainFile);
    }

    #[test]
    fn resolve_editor_state_handles_auto_system_preset_and_custom() {
        let tmp = ScopedTempDir::new("resolve");
        let custom_exe = tmp.path().join("subl.exe");
        std::fs::write(&custom_exe, b"stub").unwrap();

        let detected = vec![
            DetectedEditor {
                id: "vscode".into(),
                name: "VS Code".into(),
                binary: PathBuf::from(r"C:\Code.exe"),
                style: LaunchStyle::VsCodeGoto,
            },
            DetectedEditor {
                id: "antigravity-ide".into(),
                name: "Antigravity IDE".into(),
                binary: PathBuf::from(r"C:\Antigravity IDE.exe"),
                style: LaunchStyle::VsCodeGoto,
            },
        ];

        // Auto picks first detected
        let auto_state = resolve_editor_state_with(&AppConfig::default(), detected.clone());
        assert_eq!(auto_state.selected, "auto");
        assert_eq!(
            auto_state.active.as_ref().map(|e| e.id.as_str()),
            Some("vscode")
        );
        assert!(!auto_state.selected_missing);

        // System disables line-jump editor cleanly
        let system_cfg = AppConfig {
            line_editor: "system".into(),
            ..AppConfig::default()
        };
        let system_state = resolve_editor_state_with(&system_cfg, detected.clone());
        assert_eq!(system_state.active, None);
        assert!(!system_state.selected_missing);

        // Explicit preset found vs missing
        let agy_cfg = AppConfig {
            line_editor: "antigravity-ide".into(),
            ..AppConfig::default()
        };
        let agy_state = resolve_editor_state_with(&agy_cfg, detected.clone());
        assert_eq!(
            agy_state.active.as_ref().map(|e| e.name.as_str()),
            Some("Antigravity IDE")
        );
        assert!(!agy_state.selected_missing);

        let missing_cfg = AppConfig {
            line_editor: "zed".into(),
            ..AppConfig::default()
        };
        let missing_state = resolve_editor_state_with(&missing_cfg, detected.clone());
        assert_eq!(missing_state.active, None);
        assert!(missing_state.selected_missing);

        // Custom existing vs missing
        let custom_cfg = AppConfig {
            line_editor: "custom".into(),
            custom_line_editor_path: Some(custom_exe.clone()),
            ..AppConfig::default()
        };
        let custom_state = resolve_editor_state_with(&custom_cfg, detected.clone());
        assert_eq!(
            custom_state.active.as_ref().map(|e| e.name.as_str()),
            Some("Sublime Text")
        );
        assert!(!custom_state.selected_missing);

        let missing_custom_cfg = AppConfig {
            line_editor: "custom".into(),
            custom_line_editor_path: Some(tmp.path().join("nonexistent.exe")),
            ..AppConfig::default()
        };
        let missing_custom_state = resolve_editor_state_with(&missing_custom_cfg, detected);
        assert_eq!(missing_custom_state.active, None);
        assert!(missing_custom_state.selected_missing);
    }

    #[test]
    fn infer_custom_editor_resolves_cmd_and_bat_wrappers_to_underlying_gui_exe() {
        let tmp = ScopedTempDir::new("cmd-wrapper");

        // 1) VS Code layout: <Root>\bin\code.cmd -> <Root>\Code.exe
        let vscode_root = tmp.path().join("Microsoft VS Code");
        let vscode_bin = vscode_root.join("bin");
        std::fs::create_dir_all(&vscode_bin).unwrap();
        let code_exe = vscode_root.join("Code.exe");
        let code_cmd = vscode_bin.join("code.cmd");
        std::fs::write(&code_exe, b"stub").unwrap();
        std::fs::write(&code_cmd, b"@echo off").unwrap();

        let resolved_code = infer_custom_editor(&code_cmd);
        assert_eq!(resolved_code.name, "VS Code");
        assert_eq!(resolved_code.style, LaunchStyle::VsCodeGoto);
        assert_eq!(resolved_code.binary, code_exe);

        // 2) Cursor layout: <Root>\resources\app\bin\cursor.cmd -> <Root>\Cursor.exe
        let cursor_root = tmp.path().join("cursor");
        let cursor_bin = cursor_root.join("resources").join("app").join("bin");
        std::fs::create_dir_all(&cursor_bin).unwrap();
        let cursor_exe = cursor_root.join("Cursor.exe");
        let cursor_cmd = cursor_bin.join("cursor.cmd");
        std::fs::write(&cursor_exe, b"stub").unwrap();
        std::fs::write(&cursor_cmd, b"@echo off").unwrap();

        let resolved_cursor = infer_custom_editor(&cursor_cmd);
        assert_eq!(resolved_cursor.name, "Cursor");
        assert_eq!(resolved_cursor.style, LaunchStyle::VsCodeGoto);
        assert_eq!(resolved_cursor.binary, cursor_exe);
    }

    #[test]
    fn editor_detection_cache_reuses_within_ttl_and_refreshes_after_expiry() {
        let cache: Mutex<Option<(Instant, Vec<DetectedEditor>)>> = Mutex::new(None);
        let t0 = Instant::now();
        let mut calls = 0usize;

        let first = get_or_probe_editors_cached(&cache, Duration::from_secs(30), t0, || {
            calls += 1;
            vec![DetectedEditor {
                id: "vscode".into(),
                name: "VS Code".into(),
                binary: PathBuf::from(r"C:\Code.exe"),
                style: LaunchStyle::VsCodeGoto,
            }]
        });
        assert_eq!(calls, 1);
        assert_eq!(first.len(), 1);

        let within_ttl = get_or_probe_editors_cached(
            &cache,
            Duration::from_secs(30),
            t0 + Duration::from_secs(10),
            || {
                calls += 1;
                Vec::new()
            },
        );
        assert_eq!(calls, 1, "must hit cache within 30s TTL");
        assert_eq!(within_ttl, first);

        let after_ttl = get_or_probe_editors_cached(
            &cache,
            Duration::from_secs(30),
            t0 + Duration::from_secs(31),
            || {
                calls += 1;
                Vec::new()
            },
        );
        assert_eq!(calls, 2, "must re-probe after 30s TTL expires");
        assert!(after_ttl.is_empty());
    }
}
