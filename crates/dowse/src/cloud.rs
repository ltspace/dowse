//! 云盘占位文件状态判定（Issue #81）：在遍历、增量监听、文本抽取和 OCR 打开文件前，
//! 仅通过 Win32 文件属性位判断目标是否属于"尚未下载到本地的云端占位文件/目录"，
//! 绝不打开文件句柄、绝不跟随重解析点，避免触发 OneDrive / iCloud / 群晖 NAS Drive 等
//! 云盘客户端批量弹窗下载文件。
//!
//! 非 Windows 平台没有 Windows Cloud Files API 属性概念，全部走无副作用的桩实现
//! （判定为非云盘占位文件、用 `symlink_metadata` 不跟随符号链接），确保跨平台检查通过。

use std::path::Path;

use crate::rules::IndexRules;

/// Win32 `FILE_ATTRIBUTE_OFFLINE`：文件数据当前不在本地（脱机/归档/老式网盘占位）。
pub(crate) const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_OPEN`：文件或目录本地无物理实体，连打开/枚举都会触发下载。
pub(crate) const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`：现代 CFAPI（OneDrive / iCloud / 群晖 Drive）
/// 脱水占位文件，元数据在本地，读取内容即触发云盘自动下载。
pub(crate) const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// 只要命中这三位中的任意一位，就说明条目内容不在本地、打开或读取会触发云端下载。
///
/// 刻意**不**把 `FILE_ATTRIBUTE_REPARSE_POINT`（0x400）或 `FILE_ATTRIBUTE_UNPINNED`（0x10_0000）
/// 单独视为云端占位：
/// - 已经下载到本地的 OneDrive/iCloud/群晖文件仍带 `REPARSE_POINT`，但不会带上面三个脱机/召回位；
/// - `UNPINNED` 仅表示"允许云盘将来释放空间"，只要当前仍在本地缓存、未置召回位，即可安全索引；
///   一旦云盘实际释放空间脱水，系统会自动置上 `RECALL_ON_DATA_ACCESS`，立刻会被此掩码拦住。
const CLOUD_PLACEHOLDER_ATTR_MASK: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// 纯函数：给定 Win32 `FileAttributes` 位掩码，判断是否属于尚未下载到本地的云端占位项。
pub(crate) const fn is_cloud_placeholder_attrs(attrs: u32) -> bool {
    (attrs & CLOUD_PLACEHOLDER_ATTR_MASK) != 0
}

/// 读取路径的 Win32 文件属性位（纯元数据查询，不打开句柄、不跟随重解析点、不触发云盘下载）。
///
/// 为什么不走 `std::fs::metadata`：Rust 标准库在 Windows 上见到 `FILE_ATTRIBUTE_REPARSE_POINT`
/// （所有 CFAPI 云盘占位项都带这一位）时会回退调 `CreateFileW` 跟随重解析点，对
/// `RECALL_ON_OPEN` 目录/文件可能直接触发云盘下载。直接用 `GetFileAttributesW` 彻底规避。
#[cfg(windows)]
pub(crate) fn win32_file_attributes(path: &Path) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        None
    } else {
        Some(attrs)
    }
}

/// 判断给定磁盘路径当前是否为未下载到本地的云端占位文件/目录（不触发下载）。
#[cfg(windows)]
pub(crate) fn is_cloud_placeholder_path(path: &Path) -> bool {
    win32_file_attributes(path).is_some_and(is_cloud_placeholder_attrs)
}

#[cfg(not(windows))]
pub(crate) fn is_cloud_placeholder_path(_path: &Path) -> bool {
    false
}

/// 根据生效规则判断是否应跳过该路径（仅在 `rules.skip_cloud_placeholders` 开启时查询属性）。
pub(crate) fn should_skip_path(path: &Path, rules: &IndexRules) -> bool {
    rules.skip_cloud_placeholders && is_cloud_placeholder_path(path)
}

/// walkdir 遍历条目专用：在 Windows 上优先读取 `DirEntry::metadata()` 缓存的 `WIN32_FIND_DATA`
/// 属性位（零额外系统调用、不打开文件、不跟随重解析点），拿不到时再回退 `GetFileAttributesW`。
#[cfg(windows)]
pub(crate) fn dir_entry_is_cloud_placeholder(entry: &walkdir::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    if let Ok(meta) = entry.metadata() {
        return is_cloud_placeholder_attrs(meta.file_attributes());
    }
    is_cloud_placeholder_path(entry.path())
}

#[cfg(not(windows))]
pub(crate) fn dir_entry_is_cloud_placeholder(_entry: &walkdir::DirEntry) -> bool {
    false
}

/// 同 [`dir_entry_is_cloud_placeholder`]，用于标准库的目录条目。
#[cfg(windows)]
pub(crate) fn entry_is_cloud_placeholder(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    match entry.metadata() {
        Ok(meta) => is_cloud_placeholder_attrs(meta.file_attributes()),
        Err(_) => is_cloud_placeholder_path(&entry.path()),
    }
}

#[cfg(not(windows))]
pub(crate) fn entry_is_cloud_placeholder(_entry: &std::fs::DirEntry) -> bool {
    false
}

/// 不打开文件就读出 `(mtime 毫秒, 大小)`，比 `std::fs::metadata` 快好几倍。目录列表里的
/// 时间和大小更便宜，但文件通过另一个硬链接改过之后会一直是旧的。
///
/// 符号链接等重解析点返回 `None`，由调用方走会跟随目标的慢路径。
#[cfg(windows)]
pub(crate) fn quick_file_stat(path: &Path) -> Option<(i64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesExW, GetFileExInfoStandard,
        WIN32_FILE_ATTRIBUTE_DATA,
    };
    use windows::core::PCWSTR;

    /// 1601 年到 1970 年之间有多少个 100 纳秒。
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    const TICKS_PER_MS: u64 = 10_000;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    unsafe {
        GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            GetFileExInfoStandard,
            std::ptr::from_mut(&mut data).cast(),
        )
    }
    .ok()?;
    if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return None;
    }
    let join = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
    let written = data.ftLastWriteTime;
    let ticks = join(written.dwHighDateTime, written.dwLowDateTime);
    let mtime = ticks.saturating_sub(UNIX_EPOCH_TICKS) / TICKS_PER_MS;
    Some((mtime as i64, join(data.nFileSizeHigh, data.nFileSizeLow)))
}

#[cfg(not(windows))]
pub(crate) fn quick_file_stat(_path: &Path) -> Option<(i64, u64)> {
    None
}

/// 不跟随重解析点判断路径是否存在（替代会跟随重解析点的 `Path::exists()`）。
#[cfg(windows)]
pub(crate) fn path_exists_no_follow(path: &Path) -> bool {
    win32_file_attributes(path).is_some()
}

#[cfg(not(windows))]
pub(crate) fn path_exists_no_follow(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// 不跟随重解析点判断路径是否为目录（替代会跟随重解析点的 `Path::is_dir()`）。
#[cfg(windows)]
pub(crate) fn is_dir_no_follow(path: &Path) -> bool {
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    win32_file_attributes(path).is_some_and(|attrs| (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0)
}

#[cfg(not(windows))]
pub(crate) fn is_dir_no_follow(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.is_dir())
        .unwrap_or(false)
}

/// Win32 `IO_REPARSE_TAG_MOUNT_POINT`（NTFS 目录联接点 Junction / 卷挂载点）。
#[cfg(windows)]
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
/// Win32 `IO_REPARSE_TAG_SYMLINK`（文件或目录符号链接）。
#[cfg(windows)]
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

#[cfg(windows)]
const fn is_symlink_or_junction_reparse_tag(tag: u32) -> bool {
    matches!(tag, IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT)
}

/// 不跟随目标地判定路径自身是否为符号链接或 NTFS 目录联接点（Junction）。
///
/// 在 Windows 上：
/// - 普通本地文件无 `FILE_ATTRIBUTE_REPARSE_POINT`（`0x400`），通过 `GetFileAttributesW`
///   一次元数据读取即可 O(1) 返回 `false`，零句柄打开、绝不触发云盘水合；
/// - 仅当携带 `FILE_ATTRIBUTE_REPARSE_POINT` 时，用 `FindFirstFileW` 读取
///   `WIN32_FIND_DATAW.dwReserved0` 重解析标签，精准拦截 `IO_REPARSE_TAG_SYMLINK`
///   （`0xA000000C`）与 `IO_REPARSE_TAG_MOUNT_POINT`（`0xA0000003`），**绝不**误杀
///   正常的 OneDrive / iCloud 已水合云盘文件（`0x9000*` CFAPI 标签）。
#[cfg(windows)]
pub(crate) fn is_symlink_path(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FindClose, FindFirstFileW, WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    let Some(attrs) = win32_file_attributes(path) else {
        return std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
    };
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
        return false;
    }

    // FindFirstFileW 不接受末尾带反斜杠的目录名（盘符根本身如 `C:\` 除外）。
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed.ends_with(':') {
        return false;
    }
    let wide: Vec<u16> = std::ffi::OsStr::new(trimmed)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut find_data = WIN32_FIND_DATAW::default();
    if let Ok(handle) = unsafe { FindFirstFileW(PCWSTR(wide.as_ptr()), &mut find_data) } {
        unsafe {
            let _ = FindClose(handle);
        }
        if (find_data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
            && is_symlink_or_junction_reparse_tag(find_data.dwReserved0)
        {
            return true;
        }
        return false;
    }

    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub(crate) fn is_symlink_path(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x0000_0020;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const FILE_ATTRIBUTE_PINNED: u32 = 0x0008_0000;
    const FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;

    #[test]
    fn placeholder_attr_mask_identifies_all_dehydrated_cloud_states() {
        assert!(is_cloud_placeholder_attrs(FILE_ATTRIBUTE_OFFLINE));
        assert!(is_cloud_placeholder_attrs(FILE_ATTRIBUTE_RECALL_ON_OPEN));
        assert!(is_cloud_placeholder_attrs(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        // 典型 OneDrive / iCloud / 群晖 Drive 云端占位属性组合。
        assert!(is_cloud_placeholder_attrs(
            FILE_ATTRIBUTE_ARCHIVE
                | FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_UNPINNED
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        // 典型 iCloud / 群晖云端未展开目录属性组合。
        assert!(is_cloud_placeholder_attrs(
            0x10 | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_OPEN
        ));
    }

    #[test]
    fn placeholder_attr_mask_allows_normal_and_locally_hydrated_cloud_files() {
        // 普通本地文件。
        assert!(!is_cloud_placeholder_attrs(FILE_ATTRIBUTE_ARCHIVE));
        // 已下载到本地且"始终保留"的云盘文件（带 REPARSE_POINT + PINNED，无召回位）。
        assert!(!is_cloud_placeholder_attrs(
            FILE_ATTRIBUTE_ARCHIVE | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_PINNED
        ));
        // 已在本地缓存但标记 UNPINNED 的云盘文件（尚未脱水，不含召回位）。
        assert!(!is_cloud_placeholder_attrs(
            FILE_ATTRIBUTE_ARCHIVE | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_UNPINNED
        ));
    }

    #[cfg(windows)]
    #[test]
    fn offline_attribute_on_real_file_and_dir_is_detected_without_opening() {
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE as WIN_OFFLINE, SetFileAttributesW,
        };
        use windows::core::HSTRING;

        let dir = tempfile::tempdir().unwrap();
        let local_file = dir.path().join("local.txt");
        let cloud_file = dir.path().join("cloud.txt");
        let cloud_dir = dir.path().join("cloud-folder");
        std::fs::write(&local_file, "local").unwrap();
        std::fs::write(&cloud_file, "cloud").unwrap();
        std::fs::create_dir_all(&cloud_dir).unwrap();

        unsafe {
            SetFileAttributesW(&HSTRING::from(cloud_file.as_os_str()), WIN_OFFLINE).unwrap();
            SetFileAttributesW(&HSTRING::from(cloud_dir.as_os_str()), WIN_OFFLINE).unwrap();
        }

        let skip_on = IndexRules::default();
        let skip_off = IndexRules {
            skip_cloud_placeholders: false,
            ..IndexRules::default()
        };

        assert!(!should_skip_path(&local_file, &skip_on));
        assert!(should_skip_path(&cloud_file, &skip_on));
        assert!(should_skip_path(&cloud_dir, &skip_on));
        assert!(is_dir_no_follow(&cloud_dir));
        assert!(!is_dir_no_follow(&cloud_file));
        assert!(path_exists_no_follow(&cloud_file));
        assert!(!should_skip_path(&cloud_file, &skip_off));

        // 模拟"用户把云盘文件下载到本地"（清除 OFFLINE 属性）：立刻恢复可索引。
        unsafe {
            SetFileAttributesW(
                &HSTRING::from(cloud_file.as_os_str()),
                FILE_ATTRIBUTE_NORMAL,
            )
            .unwrap();
        }
        assert!(!should_skip_path(&cloud_file, &skip_on));
    }

    #[cfg(windows)]
    #[test]
    fn reparse_tag_filter_blocks_symlink_and_junction_but_allows_cfapi_cloud_tags() {
        assert!(is_symlink_or_junction_reparse_tag(0xA000_000C));
        assert!(is_symlink_or_junction_reparse_tag(0xA000_0003));
        // OneDrive / iCloud CFAPI 已水合云文件的 IO_REPARSE_TAG_CLOUD* (0x9000_001A 等) 绝不误拦。
        assert!(!is_symlink_or_junction_reparse_tag(0x9000_001A));
        assert!(!is_symlink_or_junction_reparse_tag(0x9000_101A));
        assert!(!is_symlink_or_junction_reparse_tag(0));

        let dir = tempfile::tempdir().unwrap();
        let target_dir = dir.path().join("real_dir");
        let real_file = target_dir.join("doc.txt");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(&real_file, "hello").unwrap();
        assert!(!is_symlink_path(&real_file));
        assert!(!is_symlink_path(&target_dir));

        // NTFS 目录联接点（mklink /J）无需管理员权限，必须被识别为重解析跳转链接。
        let junction_dir = dir.path().join("junction_dir");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction_dir)
            .arg(&target_dir)
            .output()
            .unwrap();
        assert!(status.status.success(), "mklink /J failed: {status:?}");
        assert!(is_symlink_path(&junction_dir));
    }
}
