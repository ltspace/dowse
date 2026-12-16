//! 崩溃取证设施：把进程的 stdout/stderr 重定向到
//! `%LOCALAPPDATA%\dowse\data\logs\dowse.log`（按体积轮转，2 个文件封顶），
//! 再挂一个 panic hook 记下崩溃线程/位置/信息。
//!
//! release 构建用 `windows_subsystem = "windows"`（见 main.rs）没有控制台，
//! 之前散布在 dowse/dowse-app 各处排障用的日志都在这里统一接住。
//! 必须在 `run()` 最开始调用。
//!
//! 只记生命周期/错误/降级事件，不记每次搜索——见 `log_info` / `log_warn` / `log_error`。

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

/// 单个日志文件的体积上限，超过就轮转。崩溃排查用的日志量不大，5MB 在正常
/// 使用节奏下能覆盖相当长的运行时间。
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

fn log_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "dowse").map(|dirs| dirs.data_local_dir().join("logs"))
}

fn log_file_path(dir: &Path) -> PathBuf {
    dir.join("dowse.log")
}

/// 轮转：当前文件超过体积上限时，把它挪成 `.1`（覆盖旧的 `.1`），空出一个
/// 全新的 `dowse.log`。总共只保留 2 个文件——够崩溃复盘用，不无限堆积。
fn rotate_if_needed(dir: &Path) {
    let current = log_file_path(dir);
    let Ok(meta) = std::fs::metadata(&current) else {
        return;
    };
    if meta.len() < MAX_LOG_BYTES {
        return;
    }
    let rotated = dir.join("dowse.log.1");
    let _ = std::fs::remove_file(&rotated);
    let _ = std::fs::rename(&current, &rotated);
}

/// 初始化：建目录、按需轮转、打开日志文件、重定向 stdout/stderr、挂 panic hook。
/// 任何一步失败都只是放弃日志能力，不影响应用正常启动——诊断设施本身不该
/// 成为新的故障点。
pub fn init() {
    let Some(dir) = log_dir() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    rotate_if_needed(&dir);

    let path = log_file_path(&dir);
    let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };

    #[cfg(target_os = "windows")]
    redirect_std_handles(&file);
    // `SetStdHandle` only points the process-global STD_ERROR_HANDLE/
    // STD_OUTPUT_HANDLE table entries at this handle *value*——it does not
    // take ownership or bump any refcount. Deliberately leak `file` so the handle
    // stays open for the lifetime of the process.
    std::mem::forget(file);

    log_info(
        "startup",
        &format!(
            "dowse {} 启动 (pid={})",
            env!("CARGO_PKG_VERSION"),
            std::process::id()
        ),
    );
    install_panic_hook();
}

/// 把当前进程的 STD_OUTPUT_HANDLE / STD_ERROR_HANDLE 都指向日志文件的底层 Win32
/// 句柄，并清除 `HANDLE_FLAG_INHERIT` 避免外部子进程（Cursor / VS Code / Explorer）
/// 继承写入句柄污染 `dowse.log`。
#[cfg(target_os = "windows")]
fn redirect_std_handles(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
    };
    use windows::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};

    let handle = HANDLE(file.as_raw_handle());
    unsafe {
        let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
        let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
    }
}

fn should_log_panic() -> bool {
    !dowse::is_extract_panic_suppressed()
}

/// 挂 panic hook：崩溃时把线程名、位置、payload 落一行 ERROR 日志，再链到系统默认 hook。
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !should_log_panic() {
            return;
        }
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string panic payload>".to_string());
        log_error(
            "panic",
            &format!("线程 [{thread_name}] 在 {location} 崩溃: {payload}"),
        );
        default_hook(info);
    }));
}

pub fn log_info(component: &str, msg: &str) {
    dowse::diag::log_info(component, msg);
}

pub fn log_warn(component: &str, msg: &str) {
    dowse::diag::log_warn(component, msg);
}

pub fn log_error(component: &str, msg: &str) {
    dowse::diag::log_error(component, msg);
}

pub fn log_line(component: &str, msg: &str) {
    log_info(component, msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_log_panic_is_true_outside_caught_extraction() {
        assert!(should_log_panic());
    }
}
