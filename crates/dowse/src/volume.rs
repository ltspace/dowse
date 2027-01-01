//! 卷能力探测：一个监听根该走 NTFS MFT/USN 快车道还是 walkdir/notify 慢车道
//! （[`probe_root_capability`]，见 [`RootCapability`]）。判定结果按卷缓存，
//! 进程生命周期内只探测一次——权限令牌和卷文件系统类型在进程运行期间不会
//! 变化。诚实降级：拿不到卷句柄（非管理员）就静默走慢车道，不报错、不崩溃。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::cursor::VolumeKey;

/// 一个监听根按卷判定后的结论（设计文档第一节的降级判定框图）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RootCapability {
    /// NTFS + 拿得到卷句柄（管理员权限）：走 MFT 快速枚举 + USN 事件源。
    Fast { volume: VolumeKey },
    /// 走现有 walkdir + notify 路径。reason 只给日志看，不影响行为——
    /// 两条路径产出的事件和文档完全一致，上层感知不到差别（设计文档原话）。
    Fallback { reason: String },
}

/// 从一个绝对路径推出它所在卷的标识（大写盘符+冒号，如 `"C:"`）。
/// 用 `Path::components()` 的 `Prefix` 分量——这是 std 里天然跨平台存在的
/// API（非 Windows 平台上 Windows 风格路径就是不会匹配到 Prefix，返回
/// None，不需要额外 cfg）。
pub(crate) fn volume_key(path: &Path) -> Option<VolumeKey> {
    use std::path::{Component, Prefix};
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(format!("{}:", (letter as char).to_ascii_uppercase()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// 把 `GetVolumePathNameW` 返回的卷根路径规范化为统一缓存键（剥除 `\\?\`、统一反斜杠、
/// 小写并确保单个末尾反斜杠，如 `"c:\\"` 或子目录挂载点 `"c:\\mnt\\disk2\\"`）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn normalize_volume_root_key(raw_vol_root: &str) -> String {
    let clean = crate::display_path(raw_vol_root).replace('/', r"\");
    let trimmed = clean.trim_end_matches('\\');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!(r"{}\", trimmed.to_lowercase())
    }
}

/// 判断规范化后的卷根路径是否精确为标准盘符根 `x:\`（排除 `c:\mnt\disk2\` 等目录挂载卷与 UNC 路径）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn is_standard_drive_root(normalized_vol_root: &str) -> bool {
    let bytes = normalized_vol_root.as_bytes();
    bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

/// 每卷（按 `GetVolumePathNameW` 规范化卷根路径如 `"c:\\"` 或 `"c:\\mnt\\disk2\\"` 隔离，
/// 而非裸盘符 `"C:"`）的判定结果只探测一次、进程生命周期内复用。原因有两条：
///
/// 1. 语义上站得住：Windows 进程的权限令牌（是否管理员）在整个进程生命周期
///    内不会变——"以管理员身份运行"是启动时的选择，不是运行期可以切换的
///    状态；卷的文件系统类型（NTFS/ReFS/非 NTFS）和挂载点拓扑在运行期也稳定。
///    按 `volume_root_path` 隔离缓存可确保挂载到 `C:\mnt\disk2` 的 ReFS Dev Drive
///    或独立子卷绝不会与宿主 `C:\` 互相串扰缓存。
/// 2. 实测发现的真实代价：非管理员权限下反复尝试开原始卷句柄
///    （`\\.\C:`，见 platform::open_volume_handle）虽然每次都会诚实失败、
///    正确降级，但在本机测试中观察到一个会重复触发的副作用——紧跟在失败的
///    探测调用之后，同一进程里对**无关文件**（tantivy 索引的临时分段文件）
///    的写入偶发被拒绝访问。把探测次数降到每卷挂载根一次，从源头规避副作用。
static CAPABILITY_CACHE: LazyLock<Mutex<HashMap<String, RootCapability>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 只给集成测试用的逃生舱：设了这个环境变量（任意非空值）就无条件判定
/// Fallback，连 NTFS/管理员探测都不做。跟 `DOWSE_INDEX_DIR`
/// （src/bin/dowse/main.rs）同一类东西——只给测试用，不是产品对外配置项。
///
/// 动机：CI 跑机（GitHub Actions windows-latest）是管理员身份，`rebuild_index`/
/// `watch_roots_auto` 在这种环境下会真的走 MFT 快速枚举，而它枚举的是**整卷**
/// （系统盘 C: 实测 ~130 万条 MFT 记录，几十秒量级），远超"只需要索引能用"的
/// 普通集成测试（ocr_pipeline/e2e_watch/incremental/reconcile 等）原本设计的
/// 轮询等待预算——这类测试只关心索引结果对不对，不关心走的是哪条车道。之前
/// 靠反复放宽轮询超时来兜（见 e2e_watch.rs 模块文档的排障记录）治标不治本，
/// 每次 CI 随机冲垮一个不同的测试。这个逃生舱让那些测试改成确定性地走
/// walkdir + notify 慢车道，快、稳定，且两条车道产出的文档/事件本来就承诺
/// 完全一致（设计文档原话），走慢车道不改变被测行为。
///
/// `tests/ntfs_fast_path.rs` 是唯一的例外：它就是专门验证真快车道（MFT 枚举 +
/// USN Journal）本身的测试，绝不能设这个变量，否则会在管理员环境下也静默
/// 退化成只测降级路径，白白丢失覆盖。
const FORCE_SLOW_LANE_ENV: &str = "DOWSE_FORCE_SLOW_LANE";

/// 探测一个监听根应该走快车道还是慢车道。诚实降级：拿不到卷句柄（非管理员）
/// 就静默走现有 notify 路径，不报错、不崩溃，只打一行日志说明原因
/// （设计文档"与现有架构的关系"一节："诚实降级：落到哪条路径、为什么，
/// 写日志"）。按卷缓存结果，见 `CAPABILITY_CACHE` 的文档。
pub(crate) fn probe_root_capability(root: &Path) -> RootCapability {
    // `dowse` 自己 `#[cfg(test)] mod tests`（indexer.rs/meta.rs/roots.rs/
    // searcher.rs/status.rs/updater.rs 等）里散落的几十处 `rebuild_index` 调用
    // 同样只关心索引结果对不对，不关心走哪条车道——同上面 `FORCE_SLOW_LANE_ENV`
    // 一个动机，但这些是库自身的单元测试，不值得每个调用点都手动加一次逃生舱。
    // `cfg!(test)` 在这里是精确的开关：它只在 `dowse` 编译自己的单元测试
    // 二进制（`cargo test -p dowse --lib`）时为真；`tests/*.rs` 下的集成
    // 测试（含 `ntfs_fast_path.rs`）是把 `dowse` 当普通依赖库链接，编译时
    // 不带 `--cfg test`，不受这条短路影响，快车道覆盖不受损。
    if cfg!(test) || std::env::var_os(FORCE_SLOW_LANE_ENV).is_some() {
        return RootCapability::Fallback {
            reason: crate::i18n::tr_str(
                "测试环境（cfg(test) 或 DOWSE_FORCE_SLOW_LANE 逃生舱），强制走慢车道",
            )
            .to_string(),
        };
    }

    let Some(cache_key) = platform::volume_cache_key(root) else {
        // 连卷根路径都解析不出来（如目标卷当前完全离线未挂载），不写入长生命周期缓存，
        // 让移动盘稍后插入重建/重连时能重新探测真实卷能力。
        let capability = platform::probe(root);
        log_capability(root, &capability);
        return capability;
    };

    if let Some(cached) = CAPABILITY_CACHE
        .lock()
        .expect("capability cache mutex poisoned")
        .get(&cache_key)
    {
        return cached.clone();
    }

    let capability = platform::probe(root);
    log_capability(root, &capability);
    CAPABILITY_CACHE
        .lock()
        .expect("capability cache mutex poisoned")
        .insert(cache_key, capability.clone());
    capability
}

fn log_capability(root: &Path, capability: &RootCapability) {
    match capability {
        RootCapability::Fast { volume } => {
            crate::diag::log_info(
                "volume",
                tr!("{volume}: NTFS + 管理员权限，启用 MFT/USN 快速路径"),
            );
        }
        RootCapability::Fallback { reason } => {
            crate::diag::log_info(
                "volume",
                tr!(
                    "{}: 走现有 walkdir + notify 路径（{reason}）",
                    crate::display_path(&root.to_string_lossy())
                ),
            );
        }
    }
}

/// 供集成测试用的权限护栏：这个路径能不能走 NTFS 快速路径（MFT 枚举 +
/// USN Journal）。跟 `dowse::is_available()`（OCR 语言包探测）是同一个
/// 用途——测试开头先探测一次，探测不到就打印原因跳过，不需要管理员权限的
/// 测试永远能跑，需要的测试在非管理员机器/CI 上不会把构建搞红。
pub fn ntfs_fast_path_available(root: &Path) -> bool {
    matches!(probe_root_capability(root), RootCapability::Fast { .. })
}

/// 判定路径所在卷的驱动器类型，返回稳定小写枚举字符串：
/// `"fixed"` / `"removable"` / `"network"` / `"cdrom"` / `"ramdisk"` / `"unknown"`。
pub(crate) fn drive_kind(path: &Path) -> &'static str {
    use std::path::{Component, Prefix};
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    {
        return "network";
    }
    platform::drive_kind(path)
}

/// `path` 当前所在卷的标识：文件系统序列号。它跟盘符无关，换一个盘符、换一台电脑
/// 都不变，重新格式化才会变。
///
/// 只认本机的固定盘和可移动盘。网络盘、光盘、`subst` 出来的盘符没有自己的序列号
/// （读到的是背后那个卷的），一律返回 `None`，相当于"不做身份核对"。
pub(crate) fn volume_id(path: &Path) -> Option<String> {
    #[cfg(test)]
    if let Some(simulated) = simulated::volume_id(path) {
        return simulated;
    }
    platform::volume_id(path)
}

/// 在别的盘符上找标识为 `id` 的卷，返回 `root` 在那里对应的路径。通常是零个或一个；
/// 克隆出来的盘标识相同，可能有多个。
pub(crate) fn locations_on_volume(root: &Path, id: &str) -> Vec<PathBuf> {
    #[cfg(test)]
    if let Some(simulated) = simulated::locations_on_volume(root, id) {
        return simulated;
    }
    let raw = root.to_string_lossy();
    // 盘符在开头，或者紧跟在 `\\?\` 之后。
    let at = if raw.starts_with(r"\\?\") { 4 } else { 0 };
    let bytes = raw.as_bytes();
    if !(bytes.get(at).is_some_and(u8::is_ascii_alphabetic) && bytes.get(at + 1) == Some(&b':')) {
        return Vec::new();
    }
    platform::mounted_letters()
        .into_iter()
        .filter(|letter| volume_id(Path::new(&format!(r"{letter}:\"))).as_deref() == Some(id))
        .map(|letter| PathBuf::from(format!("{}{letter}{}", &raw[..at], &raw[at + 1..])))
        .collect()
}

/// 根目录相对于它所在的卷处在什么状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VolumePresence {
    /// 卷在线，而且就是当初索引的那一个（或者没有可核对的标识）。
    Here,
    /// 卷没有连接。
    Absent,
    /// 同一个盘符（或挂载点）现在是另一个卷。
    Replaced,
}

/// 核对 `root` 所在的卷是不是当初记下的 `recorded`。
pub(crate) fn volume_presence(root: &Path, recorded: Option<&str>) -> VolumePresence {
    match (recorded, volume_id(root)) {
        (Some(recorded), Some(current)) if recorded == current => VolumePresence::Here,
        (Some(_), Some(_)) => VolumePresence::Replaced,
        (Some(_), None) => VolumePresence::Absent,
        (None, Some(_)) => VolumePresence::Here,
        // 没有标识可比：盘根（或网络共享）还在就当在线。
        (None, None) => match root.ancestors().last() {
            Some(base) if base.as_os_str().is_empty() || base.exists() => VolumePresence::Here,
            _ => VolumePresence::Absent,
        },
    }
}

/// 打开一个原始卷句柄（`\\.\C:` 形式），mft.rs/usn.rs 共用。只在 Windows 上
/// 存在——调用方（indexer.rs/watcher.rs 的 fast-path 分支）本身也是
/// `#[cfg(windows)]` 限定的，不需要跨平台桩实现。
#[cfg(windows)]
pub(crate) fn open_volume_handle(
    volume: &VolumeKey,
) -> windows::core::Result<windows::Win32::Foundation::HANDLE> {
    platform::open_volume_handle(volume)
}

/// `path` 在机械硬盘上。查不出来（网络盘、部分 U 盘）当作不是。
pub(crate) fn is_on_spinning_disk(path: &Path) -> bool {
    #[cfg(windows)]
    {
        volume_key(path).is_some_and(|volume| platform::has_seek_penalty(&volume))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
        GetLogicalDrives, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
        GetVolumePathNameW, OPEN_EXISTING,
    };
    use windows::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
    };
    use windows::core::PCWSTR;

    use super::{RootCapability, is_standard_drive_root, normalize_volume_root_key, volume_key};

    /// 把 root 归一到卷根路径（如 `C:\Users\foo\docs` -> `C:\`，或子目录挂载点 `C:\mnt\disk2\a` -> `C:\mnt\disk2\`），
    /// GetVolumeInformationW 查文件系统名与缓存键隔离均以此为准。
    fn volume_root_path(root: &Path) -> Option<Vec<u16>> {
        use std::os::windows::ffi::OsStrExt;

        let wide: Vec<u16> = root
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut buf = vec![0u16; 261];
        unsafe { GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut buf) }.ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        buf.truncate(len);
        Some(buf)
    }

    pub(super) fn volume_cache_key(root: &Path) -> Option<String> {
        let raw = String::from_utf16_lossy(&volume_root_path(root)?);
        let key = normalize_volume_root_key(&raw);
        // 带上卷标识：同一个盘符换了盘要重新探测。
        (!key.is_empty()).then(|| format!("{key}|{}", volume_id(root).unwrap_or_default()))
    }

    /// 空读卡器会让 Win32 弹出"请插入磁盘"对话框，查询期间关掉它。
    struct QuietErrors(THREAD_ERROR_MODE);

    impl QuietErrors {
        fn new() -> Self {
            let mut previous = THREAD_ERROR_MODE::default();
            let _ = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&mut previous)) };
            Self(previous)
        }
    }

    impl Drop for QuietErrors {
        fn drop(&mut self) {
            let _ = unsafe { SetThreadErrorMode(self.0, None) };
        }
    }

    pub(super) fn mounted_letters() -> Vec<char> {
        let mask = unsafe { GetLogicalDrives() };
        ('A'..='Z')
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, letter)| letter)
            .collect()
    }

    pub(super) fn volume_id(path: &Path) -> Option<String> {
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;

        let _quiet = QuietErrors::new();
        // 剥掉 `\\?\`：GetVolumeNameForVolumeMountPointW 不接受带前缀的盘根。
        let clean = crate::display_path(&path.to_string_lossy());
        let mut root = volume_root_path(Path::new(&clean))?;
        root.push(0);
        let root = PCWSTR(root.as_ptr());
        if !matches!(
            unsafe { GetDriveTypeW(root) },
            DRIVE_REMOVABLE | DRIVE_FIXED
        ) {
            return None;
        }
        // `subst` 盘符不是真正的挂载点，这一步会失败。
        let mut name = [0u16; 64];
        unsafe { GetVolumeNameForVolumeMountPointW(root, &mut name) }.ok()?;
        let mut serial = 0u32;
        unsafe { GetVolumeInformationW(root, None, Some(&mut serial), None, None, None) }.ok()?;
        (serial != 0).then(|| format!("{serial:08x}"))
    }

    fn query_filesystem_name(volume_root: &[u16]) -> Option<String> {
        let mut z_root = Vec::with_capacity(volume_root.len() + 1);
        z_root.extend_from_slice(volume_root);
        z_root.push(0);
        let mut fs_name = vec![0u16; 32];
        unsafe {
            GetVolumeInformationW(
                PCWSTR(z_root.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_name),
            )
        }
        .ok()?;
        let len = fs_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(fs_name.len());
        Some(String::from_utf16_lossy(&fs_name[..len]))
    }

    /// 试着开一个原始卷句柄（`\\.\C:` 形式）。开不开得下来就是"有没有管理员
    /// 权限"的诚实检验——设计文档明确用这个信号做降级判定，不额外查进程
    /// token/权限位。mft.rs/usn.rs 也用这个函数开长期持有的卷句柄，不是只有
    /// 探测阶段才用——两边共用同一份 FFI，别各写一遍。
    pub(crate) fn open_volume_handle(volume: &str) -> windows::core::Result<HANDLE> {
        let mut device_path: Vec<u16> = r"\\.\".encode_utf16().collect();
        device_path.extend(volume.encode_utf16());
        device_path.push(0);

        unsafe {
            CreateFileW(
                PCWSTR(device_path.as_ptr()),
                windows::Win32::Storage::FileSystem::FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
    }

    /// 只查询设备属性，不需要读权限，也就不需要管理员。
    pub(super) fn has_seek_penalty(volume: &str) -> bool {
        use windows::Win32::System::IO::DeviceIoControl;
        use windows::Win32::System::Ioctl::{
            DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
            STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty,
        };

        let device: Vec<u16> = format!("\\\\.\\{volume}\0").encode_utf16().collect();
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut returned = 0u32;
        unsafe {
            let Ok(handle) = CreateFileW(
                PCWSTR(device.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) else {
                return false;
            };
            let asked = DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some((&raw const query).cast()),
                size_of_val(&query) as u32,
                Some((&raw mut answer).cast()),
                size_of_val(&answer) as u32,
                Some(&mut returned),
                None,
            );
            let _ = CloseHandle(handle);
            asked.is_ok() && answer.IncursSeekPenalty != 0
        }
    }

    pub(super) fn drive_kind(path: &Path) -> &'static str {
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        const DRIVE_REMOTE: u32 = 4;
        const DRIVE_CDROM: u32 = 5;
        const DRIVE_RAMDISK: u32 = 6;

        let root_wide: Option<Vec<u16>> = volume_key(path)
            .map(|vol| {
                format!(r"{vol}\")
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect()
            })
            .or_else(|| {
                let mut v = volume_root_path(path)?;
                v.push(0);
                Some(v)
            });
        let Some(root_wide) = root_wide else {
            return "unknown";
        };
        let kind = unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) };
        match kind {
            DRIVE_FIXED => "fixed",
            DRIVE_REMOVABLE => "removable",
            DRIVE_REMOTE => "network",
            DRIVE_CDROM => "cdrom",
            DRIVE_RAMDISK => "ramdisk",
            _ => "unknown",
        }
    }

    pub(super) fn probe(root: &Path) -> RootCapability {
        let Some(volume_root) = volume_root_path(root) else {
            return RootCapability::Fallback {
                reason: crate::i18n::tr_str("解析不出卷根路径").to_string(),
            };
        };
        let raw_vol_root = String::from_utf16_lossy(&volume_root);
        let norm_vol_root = normalize_volume_root_key(&raw_vol_root);
        if !is_standard_drive_root(&norm_vol_root) {
            return RootCapability::Fallback {
                reason: tr!(
                    "子目录挂载卷或非标准盘符根（{}），改用通用索引与监听路径",
                    crate::display_path(&raw_vol_root)
                ),
            };
        }
        let Some(fs_name) = query_filesystem_name(&volume_root) else {
            return RootCapability::Fallback {
                reason: crate::i18n::tr_str("读取卷文件系统信息失败").to_string(),
            };
        };
        if !fs_name.eq_ignore_ascii_case("NTFS") {
            return RootCapability::Fallback {
                reason: tr!("非 NTFS 卷（{fs_name}）"),
            };
        }
        let volume = format!(
            "{}:",
            (norm_vol_root.as_bytes()[0] as char).to_ascii_uppercase()
        );
        match open_volume_handle(&volume) {
            Ok(handle) => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                RootCapability::Fast { volume }
            }
            Err(err) => RootCapability::Fallback {
                reason: tr!("未获管理员权限，该卷改用通用索引方式，功能不受影响: {err}"),
            },
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::path::Path;

    use super::RootCapability;

    pub(super) fn volume_cache_key(_root: &Path) -> Option<String> {
        None
    }

    pub(super) fn drive_kind(_path: &Path) -> &'static str {
        "fixed"
    }

    pub(super) fn volume_id(_path: &Path) -> Option<String> {
        None
    }

    pub(super) fn mounted_letters() -> Vec<char> {
        Vec::new()
    }

    pub(super) fn probe(_root: &Path) -> RootCapability {
        RootCapability::Fallback {
            reason: crate::i18n::tr_str("非 Windows 平台").to_string(),
        }
    }
}

/// 单元测试用的假卷：把一个普通目录当作挂载点，可以随时换盘、拔盘。
#[cfg(test)]
pub(crate) mod simulated {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static MOUNTS: Mutex<Vec<(PathBuf, Option<String>)>> = Mutex::new(Vec::new());

    /// 在 `mount` 上放一个标识为 `id` 的卷；`None` 表示拔掉。
    pub(crate) fn mount(mount: &Path, id: Option<&str>) {
        let mut mounts = MOUNTS.lock().unwrap();
        mounts.retain(|(m, _)| m != mount);
        mounts.push((mount.to_path_buf(), id.map(str::to_string)));
    }

    pub(super) fn locations_on_volume(root: &Path, id: &str) -> Option<Vec<PathBuf>> {
        let mounts = MOUNTS.lock().unwrap();
        let rest = mounts
            .iter()
            .find_map(|(m, _)| crate::meta::relative_components_inside(root, m))?;
        Some(
            mounts
                .iter()
                .filter(|(_, current)| current.as_deref() == Some(id))
                .map(|(m, _)| rest.iter().fold(m.clone(), |path, name| path.join(name)))
                .collect(),
        )
    }

    pub(super) fn volume_id(path: &Path) -> Option<Option<String>> {
        let mounts = MOUNTS.lock().unwrap();
        mounts
            .iter()
            .find(|(m, _)| crate::meta::relative_components_inside(path, m).is_some())
            .map(|(_, id)| id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn volume_id_is_the_same_for_every_path_of_a_volume() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let id = volume_id(dir.path()).expect("本机磁盘应有序列号");
        assert_eq!(volume_id(&canonical), Some(id.clone()), "`\\\\?\\` 写法");
        assert_eq!(volume_id(&canonical.join("不存在")), Some(id.clone()));
        assert_eq!(volume_presence(&canonical, Some(&id)), VolumePresence::Here);
        assert_eq!(
            volume_presence(&canonical, Some("00000001")),
            VolumePresence::Replaced
        );
    }

    #[cfg(windows)]
    #[test]
    fn unplugged_drive_letter_is_absent() {
        let Some(free) = (b'D'..=b'Z')
            .rev()
            .map(|letter| format!(r"{}:\", letter as char))
            .find(|root| !Path::new(root).exists() && drive_kind(Path::new(root)) == "unknown")
        else {
            return;
        };
        for root in [format!("{free}docs"), format!(r"\\?\{free}docs")] {
            let root = Path::new(&root);
            assert_eq!(volume_id(root), None);
            assert_eq!(volume_presence(root, None), VolumePresence::Absent);
            assert_eq!(
                volume_presence(root, Some("00000001")),
                VolumePresence::Absent
            );
        }
    }

    #[test]
    fn volume_key_extracts_uppercase_drive_letter() {
        if cfg!(windows) {
            assert_eq!(
                volume_key(&PathBuf::from(r"C:\Users\foo")),
                Some("C:".to_string())
            );
            assert_eq!(
                volume_key(&PathBuf::from(r"d:\data")),
                Some("D:".to_string())
            );
        }
    }

    #[test]
    fn volume_key_of_relative_path_is_none() {
        assert_eq!(volume_key(&PathBuf::from("relative/path")), None);
    }

    #[test]
    fn drive_kind_classifies_unc_as_network() {
        if cfg!(windows) {
            assert_eq!(drive_kind(Path::new(r"\\server\share\docs")), "network");
            assert_eq!(
                drive_kind(Path::new(r"\\?\UNC\server\share\docs")),
                "network"
            );
            assert_eq!(drive_kind(Path::new(r"C:\Windows")), "fixed");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_always_falls_back() {
        let cap = probe_root_capability(&PathBuf::from("/tmp/watch"));
        assert!(matches!(cap, RootCapability::Fallback { .. }));
    }

    #[test]
    fn volume_root_normalization_isolates_mounted_folders_from_drive_roots() {
        let c_root = normalize_volume_root_key(r"C:\");
        let c_verbatim = normalize_volume_root_key(r"\\?\c:\");
        let mounted_devdrive = normalize_volume_root_key(r"C:\mnt\DevDrive\");
        let mounted_no_slash = normalize_volume_root_key(r"\\?\C:\mnt\DevDrive");
        let unc_share = normalize_volume_root_key(r"\\server\share\");

        assert_eq!(c_root, r"c:\");
        assert_eq!(c_verbatim, r"c:\");
        assert!(is_standard_drive_root(&c_root));

        assert_eq!(mounted_devdrive, r"c:\mnt\devdrive\");
        assert_eq!(mounted_no_slash, r"c:\mnt\devdrive\");
        assert_ne!(
            c_root, mounted_devdrive,
            "子目录挂载卷（如挂载到 C:\\mnt\\DevDrive 的 ReFS Dev Drive）绝不能与宿主 C:\\ 共用缓存键"
        );
        assert!(
            !is_standard_drive_root(&mounted_devdrive),
            "子目录挂载卷不是标准盘符根 X:\\，必须走 WalkDir + Notify 慢车道"
        );
        assert!(!is_standard_drive_root(&unc_share));
    }
}
