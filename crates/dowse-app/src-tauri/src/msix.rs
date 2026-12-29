//! MSIX / Microsoft Store 容器运行时适配层。
//!
//! 传统 NSIS 安装版直接运行在未打包（unpackaged）Win32 环境下；而通过 Microsoft Store
//! 分发的 `.msix` 运行在具备 Package Identity 的轻量桌面桥（Desktop Bridge）容器中，
//! 有三处行为与传统安装版不同，统一在此收口：
//!
//! 1. **开机自启（StartupTask）**：MSIX 容器会虚拟化 `HKCU\...\Run` 注册表写入，且商店
//!    审核要求桌面桥应用走 `uap5:StartupTask`（任务 ID `DowseStartup`），与 Windows 11
//!    「设置 → 应用 → 启动」面板原生联动。
//! 2. **CLI / MCP 可执行路径（AppExecutionAlias）**：MSIX 安装目录位于受 ACL 保护且随版本
//!    号变化的 `C:\Program Files\WindowsApps\<PackageFullName>\`。外部进程直接按该物理路径
//!    拉起 `dowse.exe` 既可能在版本自动升级后失效，也不会进入包身份导致看不到容器内的索引。
//!    清单声明 `uap3:AppExecutionAlias`（`dowse.exe`）后，系统会在
//!    `%LOCALAPPDATA%\Microsoft\WindowsApps\dowse.exe` 生成跨版本稳定的执行别名桩，通过该桩
//!    启动会自动激活同一个包身份、共享同一份 `%LOCALAPPDATA%` 索引。
//! 3. **资源管理器打开默认存储目录（VFS 物理路径映射）**：包内进程写入 `%LOCALAPPDATA%\dowse`
//!    会被 MSIX VFS 透明重定向至 `%LOCALAPPDATA%\Packages\<PackageFamilyName>\LocalCache\Local\dowse`，
//!    而外部 `explorer.exe` 运行在容器外，打开目录前需优先映射回真实落盘的 VFS 路径。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;

const AUTOSTART_CACHE_UNINIT: u8 = 0;
const AUTOSTART_CACHE_DISABLED: u8 = 1;
const AUTOSTART_CACHE_ENABLED: u8 = 2;

/// 进程内缓存的开机自启状态，供高频 `tray::refresh_menu` 在主 UI STA 线程零阻塞读取，
/// 彻底杜绝在 STA 线程同步 `.join()` WinRT `StartupTask` 引发消息泵重入卡死。
static AUTOSTART_CACHE: AtomicU8 = AtomicU8::new(AUTOSTART_CACHE_UNINIT);

/// 与 `AppxManifest.xml` 中 `<uap5:StartupTask TaskId="DowseStartup" />` 保持一致。
#[cfg(target_os = "windows")]
pub const STARTUP_TASK_ID: &str = "DowseStartup";

/// 与 `AppxManifest.xml` 中 `<desktop:ExecutionAlias Alias="dowse.exe" />` 保持一致。
pub const EXECUTION_ALIAS_EXE: &str = "dowse.exe";

/// 当前进程是否运行在 MSIX 包身份（Package Identity）下。
#[cfg(target_os = "windows")]
pub fn is_packaged() -> bool {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;

    static PACKAGED: OnceLock<bool> = OnceLock::new();
    *PACKAGED.get_or_init(|| {
        let mut len: u32 = 0;
        let err = unsafe { GetCurrentPackageFullName(&mut len, None) };
        err != APPMODEL_ERROR_NO_PACKAGE && len > 0
    })
}

#[cfg(not(target_os = "windows"))]
pub fn is_packaged() -> bool {
    false
}

/// 读取当前 MSIX 包的 `PackageFamilyName`（未打包环境下返回 `None`）。
#[cfg(target_os = "windows")]
pub fn package_family_name() -> Option<String> {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;
    use windows::core::PWSTR;

    static PFN: OnceLock<Option<String>> = OnceLock::new();
    PFN.get_or_init(|| {
        let mut len: u32 = 0;
        let first = unsafe { GetCurrentPackageFamilyName(&mut len, None) };
        if first != ERROR_INSUFFICIENT_BUFFER || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        let second =
            unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) };
        if second != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..end]);
        (!name.is_empty()).then_some(name)
    })
    .clone()
}

#[cfg(not(target_os = "windows"))]
pub fn package_family_name() -> Option<String> {
    None
}

/// 在 MSIX 包内为设置面板生成外部 MCP 客户端可稳定调用的 `dowse` 命令路径：
/// 优先返回 `%LOCALAPPDATA%\Microsoft\WindowsApps\dowse.exe` 执行别名绝对路径（即使 GUI
/// 客户端未继承完整终端 `PATH` 也可直接启动并自动携带 MSIX 包身份），若别名尚未就绪则回退 `"dowse"`。
pub fn resolve_packaged_cli_command(local_app_data: Option<&Path>) -> String {
    if let Some(base) = local_app_data {
        let alias = base
            .join("Microsoft")
            .join("WindowsApps")
            .join(EXECUTION_ALIAS_EXE);
        if alias.is_file() {
            return dowse::display_path(&alias.to_string_lossy());
        }
    }
    "dowse".to_string()
}

/// 将包内看到的 `%LOCALAPPDATA%\...` 路径转换为容器外 `explorer.exe` 可直接打开的真实宿主路径。
pub fn resolve_explorer_visible_dir(dir: &Path) -> PathBuf {
    if !is_packaged() {
        return dir.to_path_buf();
    }
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let pfn = package_family_name();
    resolve_explorer_visible_dir_with(dir, local_app_data.as_deref(), pfn.as_deref())
}

pub fn resolve_explorer_visible_dir_with(
    dir: &Path,
    local_app_data: Option<&Path>,
    pfn: Option<&str>,
) -> PathBuf {
    if let (Some(base), Some(family)) = (local_app_data, pfn)
        && !family.is_empty()
        && let Ok(rel) = dir.strip_prefix(base)
    {
        let vfs_dir = base
            .join("Packages")
            .join(family)
            .join("LocalCache")
            .join("Local")
            .join(rel);
        if vfs_dir.is_dir() {
            return vfs_dir;
        }
    }
    dir.to_path_buf()
}

/// 更新进程内 `autostart_enabled` 内存缓存。
pub fn update_cached_autostart(enabled: bool) {
    let val = if enabled {
        AUTOSTART_CACHE_ENABLED
    } else {
        AUTOSTART_CACHE_DISABLED
    };
    AUTOSTART_CACHE.store(val, Ordering::Release);
}

fn decode_cached_autostart(raw: u8, fallback_user_disabled: bool) -> bool {
    match raw {
        AUTOSTART_CACHE_ENABLED => true,
        AUTOSTART_CACHE_DISABLED => false,
        _ => !fallback_user_disabled,
    }
}

/// 零 I/O、零 WinRT 阻塞读取内存缓存的开机自启状态（专供主 UI STA 线程的 `tray::refresh_menu` 调用）。
/// 启动首帧后台探测尚未返回前，按 `!config.autostart_user_disabled` 给出瞬时初值，探测完成后会自动刷新菜单。
pub fn is_autostart_enabled_cached(app: &AppHandle) -> bool {
    let raw = AUTOSTART_CACHE.load(Ordering::Acquire);
    if raw != AUTOSTART_CACHE_UNINIT {
        return raw == AUTOSTART_CACHE_ENABLED;
    }
    let user_disabled = app
        .try_state::<crate::config::ConfigState>()
        .map(|cfg| cfg.get().autostart_user_disabled)
        .unwrap_or(false);
    decode_cached_autostart(raw, user_disabled)
}

/// 在后台工作线程查询操作系统真实的开机自启状态，并同步刷新内存缓存。
pub fn refresh_autostart_cache(app: &AppHandle) -> bool {
    let enabled = query_autostart_enabled_uncached(app);
    update_cached_autostart(enabled);
    enabled
}

fn query_autostart_enabled_uncached(app: &AppHandle) -> bool {
    #[cfg(target_os = "windows")]
    if is_packaged() {
        return query_msix_startup_enabled().unwrap_or(false);
    }
    app.autolaunch().is_enabled().unwrap_or(false)
}

/// 切换开机自启状态（MSIX 走 `StartupTask`，未打包走 `tauri-plugin-autostart`），
/// 并在返回前同步刷新内存缓存。应在后台工作线程（`spawn_blocking`）中调用。
pub fn set_autostart_enabled(app: &AppHandle, enable: bool) -> Result<(), String> {
    let res = set_autostart_enabled_uncached(app, enable);
    match &res {
        Ok(()) => update_cached_autostart(enable),
        Err(_) => {
            let _ = refresh_autostart_cache(app);
        }
    }
    res
}

fn set_autostart_enabled_uncached(app: &AppHandle, enable: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    if is_packaged() {
        return set_msix_startup_enabled(enable);
    }
    let mgr = app.autolaunch();
    let res = if enable { mgr.enable() } else { mgr.disable() };
    res.map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
fn query_msix_startup_enabled() -> windows::core::Result<bool> {
    use windows::ApplicationModel::{StartupTask, StartupTaskState};
    use windows::core::HSTRING;

    let task = StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK_ID))?.join()?;
    let state = task.State()?;
    Ok(matches!(
        state,
        StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy
    ))
}

#[cfg(target_os = "windows")]
fn set_msix_startup_enabled(enable: bool) -> Result<(), String> {
    use windows::ApplicationModel::{StartupTask, StartupTaskState};
    use windows::core::HSTRING;

    let task = StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK_ID))
        .and_then(|op| op.join())
        .map_err(|e| format!("读取 MSIX 启动项状态失败: {e}"))?;

    if !enable {
        task.Disable()
            .map_err(|e| format!("关闭 MSIX 开机自启失败: {e}"))?;
        return Ok(());
    }

    let new_state = task
        .RequestEnableAsync()
        .and_then(|op| op.join())
        .map_err(|e| format!("请求开启 MSIX 开机自启失败: {e}"))?;

    match new_state {
        StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy => Ok(()),
        StartupTaskState::DisabledByUser => Err(match crate::i18n::lang() {
            crate::i18n::Lang::Zh => {
                "开机自启已在 Windows「设置 → 应用 → 启动」中被手动关闭，请前往系统设置开启。"
                    .to_string()
            }
            crate::i18n::Lang::En => {
                "Startup was disabled in Windows Settings → Apps → Startup. Please re-enable Dowse there."
                    .to_string()
            }
        }),
        StartupTaskState::DisabledByPolicy => Err(match crate::i18n::lang() {
            crate::i18n::Lang::Zh => "开机自启已被当前系统组策略禁用。".to_string(),
            crate::i18n::Lang::En => "Startup is disabled by group policy.".to_string(),
        }),
        _ => Err(match crate::i18n::lang() {
            crate::i18n::Lang::Zh => "系统未允许开启开机自启。".to_string(),
            crate::i18n::Lang::En => "Windows did not enable startup task.".to_string(),
        }),
    }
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
                .join(format!("dowse-msix-test-{tag}-{}-{n}", std::process::id()));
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
    fn cargo_test_runner_is_unpackaged() {
        assert!(!is_packaged());
        assert!(package_family_name().is_none());
    }

    #[test]
    fn packaged_cli_command_prefers_execution_alias_and_falls_back_cleanly() {
        let tmp = TempDir::new("alias");
        assert_eq!(resolve_packaged_cli_command(Some(&tmp.0)), "dowse");
        assert_eq!(resolve_packaged_cli_command(None), "dowse");

        let alias_dir = tmp.0.join("Microsoft").join("WindowsApps");
        std::fs::create_dir_all(&alias_dir).unwrap();
        let alias_exe = alias_dir.join("dowse.exe");
        std::fs::write(&alias_exe, b"").unwrap();

        let got = resolve_packaged_cli_command(Some(&tmp.0));
        assert!(
            got.ends_with(r"Microsoft\WindowsApps\dowse.exe"),
            "got={got}"
        );
        assert!(!got.starts_with(r"\\?\"));
    }

    #[test]
    fn explorer_visible_dir_maps_local_appdata_into_msix_vfs_when_present() {
        let tmp = TempDir::new("vfs");
        let local = tmp.0.join("LocalAppData");
        let virtual_dir = local.join("dowse").join("data");
        let pfn = "ltspace.dowse_abcdef123456";

        // VFS 目录不存在时保持原路径（例如用户把 storage_dir 迁到了 D:\DowseIndex）。
        assert_eq!(
            resolve_explorer_visible_dir_with(&virtual_dir, Some(&local), Some(pfn)),
            virtual_dir
        );

        let vfs_real = local
            .join("Packages")
            .join(pfn)
            .join("LocalCache")
            .join("Local")
            .join("dowse")
            .join("data");
        std::fs::create_dir_all(&vfs_real).unwrap();

        assert_eq!(
            resolve_explorer_visible_dir_with(&virtual_dir, Some(&local), Some(pfn)),
            vfs_real
        );

        let custom_drive_dir = tmp.0.join("CustomDrive").join("DowseIndex");
        std::fs::create_dir_all(&custom_drive_dir).unwrap();
        assert_eq!(
            resolve_explorer_visible_dir_with(&custom_drive_dir, Some(&local), Some(pfn)),
            custom_drive_dir
        );
    }

    #[test]
    fn autostart_cache_decodes_fallback_and_updates_atomically() {
        assert!(decode_cached_autostart(AUTOSTART_CACHE_UNINIT, false));
        assert!(!decode_cached_autostart(AUTOSTART_CACHE_UNINIT, true));
        assert!(decode_cached_autostart(AUTOSTART_CACHE_ENABLED, true));
        assert!(!decode_cached_autostart(AUTOSTART_CACHE_DISABLED, false));

        update_cached_autostart(true);
        assert_eq!(
            AUTOSTART_CACHE.load(Ordering::Acquire),
            AUTOSTART_CACHE_ENABLED
        );
        update_cached_autostart(false);
        assert_eq!(
            AUTOSTART_CACHE.load(Ordering::Acquire),
            AUTOSTART_CACHE_DISABLED
        );
    }
}
