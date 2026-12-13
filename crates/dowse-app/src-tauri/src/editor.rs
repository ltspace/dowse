use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// 本机已安装且支持 `--goto file:line` 直达行号的代码编辑器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedEditor {
    /// 展示在预览区行号跳转胶囊上的简短名称（`"Cursor"` 或 `"VS Code"`）。
    pub name: &'static str,
    /// 可执行文件路径（优先取 GUI `.exe`，仅在便携环境退回 `.cmd`）。
    pub binary: PathBuf,
}

static DETECTED_EDITOR: OnceLock<Option<DetectedEditor>> = OnceLock::new();

/// 首次调用时零子进程探测本机 Cursor / VS Code 安装路径并永久缓存。
pub fn detected_editor() -> Option<&'static DetectedEditor> {
    DETECTED_EDITOR.get_or_init(detect_system_editor).as_ref()
}

/// 返回本机可用的行号跳转编辑器名称（`"Cursor"` / `"VS Code"`）。
pub fn detect_editor_name() -> Option<&'static str> {
    detected_editor().map(|editor| editor.name)
}

/// 组装传给 `--goto` 的 `"clean_path:line"` 参数（先剥除 Windows `\\?\` 前缀，避免编辑器解析冒号错位）。
pub fn format_goto_target(raw_path: &str, line: usize) -> String {
    let clean = dowse::display_path(raw_path);
    format!("{clean}:{}", line.max(1))
}

impl DetectedEditor {
    /// 启动编辑器并直接定位到指定 1-based 行号（无控制台黑框闪烁，无 shell 拼接注入面）。
    pub fn open_at_line(&self, raw_path: &str, line: usize) -> Result<(), String> {
        let goto_target = format_goto_target(raw_path, line);
        let mut cmd = std::process::Command::new(&self.binary);
        cmd.arg("--goto").arg(goto_target);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

fn detect_system_editor() -> Option<DetectedEditor> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|val| std::env::split_paths(&val).collect())
        .unwrap_or_default();

    probe_editor(
        local_app_data.as_deref(),
        program_files.as_deref(),
        program_files_x86.as_deref(),
        &path_dirs,
    )
}

fn resolve_cursor_in_dir(dir: &Path) -> Option<PathBuf> {
    let exe = dir.join("Cursor.exe");
    if exe.is_file() {
        return Some(exe);
    }
    let cmd = dir.join("cursor.cmd");
    if cmd.is_file() {
        // `%LOCALAPPDATA%\Programs\cursor\resources\app\bin\cursor.cmd` 向上三级即 GUI `Cursor.exe`
        if let Some(gui_exe) = dir
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .map(|root| root.join("Cursor.exe"))
            && gui_exe.is_file()
        {
            return Some(gui_exe);
        }
        if let Some(parent_exe) = dir.parent().map(|root| root.join("Cursor.exe"))
            && parent_exe.is_file()
        {
            return Some(parent_exe);
        }
        return Some(cmd);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let unix_bin = dir.join("cursor");
        if unix_bin.is_file() {
            return Some(unix_bin);
        }
    }
    None
}

fn resolve_vscode_in_dir(dir: &Path) -> Option<PathBuf> {
    let exe = dir.join("Code.exe");
    if exe.is_file() {
        return Some(exe);
    }
    let cmd = dir.join("code.cmd");
    if cmd.is_file() {
        // `...\Microsoft VS Code\bin\code.cmd` 向上一级即 GUI `Code.exe`
        if let Some(gui_exe) = dir.parent().map(|root| root.join("Code.exe"))
            && gui_exe.is_file()
        {
            return Some(gui_exe);
        }
        return Some(cmd);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let unix_bin = dir.join("code");
        if unix_bin.is_file() {
            return Some(unix_bin);
        }
    }
    None
}

fn probe_editor(
    local_app_data: Option<&Path>,
    program_files: Option<&Path>,
    program_files_x86: Option<&Path>,
    path_dirs: &[PathBuf],
) -> Option<DetectedEditor> {
    // 1. Cursor：标准安装路径 + PATH 直接目录扫描
    if let Some(local) = local_app_data {
        let cursor_root = local.join("Programs").join("cursor");
        if let Some(bin) = resolve_cursor_in_dir(&cursor_root) {
            return Some(DetectedEditor {
                name: "Cursor",
                binary: bin,
            });
        }
        let cursor_bin = cursor_root.join("resources").join("app").join("bin");
        if let Some(bin) = resolve_cursor_in_dir(&cursor_bin) {
            return Some(DetectedEditor {
                name: "Cursor",
                binary: bin,
            });
        }
    }
    if let Some(pf) = program_files {
        for folder in ["cursor", "Cursor"] {
            if let Some(bin) = resolve_cursor_in_dir(&pf.join(folder)) {
                return Some(DetectedEditor {
                    name: "Cursor",
                    binary: bin,
                });
            }
        }
    }
    for dir in path_dirs {
        if let Some(bin) = resolve_cursor_in_dir(dir) {
            return Some(DetectedEditor {
                name: "Cursor",
                binary: bin,
            });
        }
    }

    // 2. VS Code：标准安装路径 + PATH 直接目录扫描
    if let Some(local) = local_app_data {
        let vscode_root = local.join("Programs").join("Microsoft VS Code");
        if let Some(bin) = resolve_vscode_in_dir(&vscode_root) {
            return Some(DetectedEditor {
                name: "VS Code",
                binary: bin,
            });
        }
        if let Some(bin) = resolve_vscode_in_dir(&vscode_root.join("bin")) {
            return Some(DetectedEditor {
                name: "VS Code",
                binary: bin,
            });
        }
    }
    for pf in [program_files, program_files_x86].into_iter().flatten() {
        let vscode_root = pf.join("Microsoft VS Code");
        if let Some(bin) = resolve_vscode_in_dir(&vscode_root) {
            return Some(DetectedEditor {
                name: "VS Code",
                binary: bin,
            });
        }
        if let Some(bin) = resolve_vscode_in_dir(&vscode_root.join("bin")) {
            return Some(DetectedEditor {
                name: "VS Code",
                binary: bin,
            });
        }
    }
    for dir in path_dirs {
        if let Some(bin) = resolve_vscode_in_dir(dir) {
            return Some(DetectedEditor {
                name: "VS Code",
                binary: bin,
            });
        }
    }

    None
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
    fn probe_prefers_gui_exe_over_cmd_wrapper_on_path() {
        let tmp = ScopedTempDir::new("vscode");
        let vscode_root = tmp.path().join("CustomVSCode");
        let vscode_bin = vscode_root.join("bin");
        std::fs::create_dir_all(&vscode_bin).expect("create bin");
        let gui_exe = vscode_root.join("Code.exe");
        let cmd_wrap = vscode_bin.join("code.cmd");
        std::fs::write(&gui_exe, b"stub").expect("write exe");
        std::fs::write(&cmd_wrap, b"stub").expect("write cmd");

        let found = probe_editor(None, None, None, &[vscode_bin]).expect("detect vscode");
        assert_eq!(found.name, "VS Code");
        assert_eq!(found.binary, gui_exe);
    }

    #[test]
    fn probe_detects_cursor_from_local_appdata_and_returns_none_when_empty() {
        let tmp = ScopedTempDir::new("cursor");
        assert_eq!(probe_editor(Some(tmp.path()), None, None, &[]), None);

        let cursor_dir = tmp.path().join("Programs").join("cursor");
        std::fs::create_dir_all(&cursor_dir).expect("create cursor dir");
        let cursor_exe = cursor_dir.join("Cursor.exe");
        std::fs::write(&cursor_exe, b"stub").expect("write cursor exe");

        let found = probe_editor(Some(tmp.path()), None, None, &[]).expect("detect cursor");
        assert_eq!(found.name, "Cursor");
        assert_eq!(found.binary, cursor_exe);
    }
}
