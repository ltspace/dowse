//! 索引存储目录管理：磁盘空间占用统计、可用空间探测、共享配置路径解析、
//! 索引自排除（防止把索引目录建在被索引根目录内时无限自索引）以及安全迁移
//! （复制 → 校验 → 切换 → 清理，失败自动回滚且不动源目录）（Issue #71）。
//!
//! 索引的所有持久化产物由 4 部分组成，全部锚定在同一个存储目录下（以
//! `index_dir` 为 `<storage_dir>/index`）：
//! - `index/`（tantivy 索引目录）
//! - `index-meta.json`（schema 版本、已注册根目录、USN 游标）
//! - `index-rules.json`（索引规则）
//! - `index-ocr-queue.json`（OCR 待处理队列与已识别缓存）
//!
//! 应用主配置 `config.json` 始终留在默认数据目录（`%LOCALAPPDATA%\dowse\data\config.json`），
//! 作为桌面端、CLI 与 MCP 的唯一存储位置真源；索引产物本身则随 `storage_dir`
//! 整体迁走，避免把数百 MB～数 GB 的索引和 OCR 缓存压在系统盘。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use walkdir::WalkDir;

use crate::indexer::remove_dir_all_retrying;
use crate::meta::{
    IndexMetaState, acquire_writer_lock, best_effort_normalize, inspect_index_meta,
    is_safe_generation_id, lexical_same_path, meta_lock_sibling_path, path_is_same,
    path_is_same_or_inside, same_root_path, writer_lock_sibling_path,
};

/// 迁移前要求目标卷额外预留的安全余量（16 MiB），避免目标盘被塞到 0 字节导致
/// tantivy 打开索引或后续写入立即失败。
const MIN_FREE_SPACE_MARGIN_BYTES: u64 = 16 * 1024 * 1024;

/// 迁移暂存前缀：全部暂存文件/目录留在目标存储目录内，方便同卷原子 rename，
/// 并在自排除判定里一并跳过。
const MIGRATE_STAGING_PREFIX: &str = ".dowse-migrate-";

/// 索引存储目录 4 项产物的落盘体积明细（字节）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StorageUsage {
    /// 4 项产物的总占用字节数。
    pub total_bytes: u64,
    /// `index/` 目录内全部文件的总字节数。
    pub index_bytes: u64,
    /// `<stem>-meta.json` 字节数（不存在时为 0）。
    pub meta_bytes: u64,
    /// `<stem>-rules.json` 字节数（不存在时为 0）。
    pub rules_bytes: u64,
    /// `<stem>-ocr-queue.json` 字节数（不存在时为 0）。
    pub ocr_queue_bytes: u64,
}

/// 一次存储文件复制与校验迁移的结果摘要（不包含旧目录清理，调用方需在切换配置并
/// 释放旧 `Searcher` / 监听句柄后再调 [`cleanup_old_storage`]）。
#[derive(Debug, Clone)]
pub struct MigrationOutcome {
    /// 迁移前的 `index_dir`（如 `C:\...\data\index`）。
    pub old_index_dir: PathBuf,
    /// 迁移后的 `index_dir`（如 `D:\DowseIndex\index`）。
    pub new_index_dir: PathBuf,
    /// 本次复制到目标目录的累计字节数。
    pub copied_bytes: u64,
    /// 源位置是否包含有效的可搜索引（为 `true` 时已通过目标侧只读 `Searcher::open` 校验）。
    pub had_existing_index: bool,
}

fn index_stem(index_dir: &Path) -> &str {
    index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index")
}

/// 返回 `index_dir` 对应的元数据兄弟文件路径（`<index_dir>-meta.json`）。
pub fn meta_sibling_path(index_dir: &Path) -> PathBuf {
    index_dir.with_file_name(format!("{}-meta.json", index_stem(index_dir)))
}

/// 返回 `index_dir` 对应的索引规则兄弟文件路径（`<index_dir>-rules.json`）。
pub fn rules_sibling_path(index_dir: &Path) -> PathBuf {
    index_dir.with_file_name(format!("{}-rules.json", index_stem(index_dir)))
}

/// 返回 `index_dir` 对应的 OCR 队列兄弟文件路径（`<index_dir>-ocr-queue.json`）。
pub fn ocr_queue_sibling_path(index_dir: &Path) -> PathBuf {
    index_dir.with_file_name(format!("{}-ocr-queue.json", index_stem(index_dir)))
}

/// 返回 `index_dir` 对应的 OCR WinRT 在途崩溃账本兄弟文件路径（`<index_dir>-ocr-inflight.json`）。
pub(crate) fn ocr_inflight_sibling_path(index_dir: &Path) -> PathBuf {
    index_dir.with_file_name(format!("{}-ocr-inflight.json", index_stem(index_dir)))
}

/// 返回 `index_dir` 对应的半清理残留标记文件路径（`<index_dir>-abandoned.marker`）。
pub(crate) fn abandoned_marker_sibling_path(index_dir: &Path) -> PathBuf {
    index_dir.with_file_name(format!("{}-abandoned.marker", index_stem(index_dir)))
}

fn is_atomic_sibling_tmp_filename(name: &str, stem: &str) -> bool {
    let Some(after_dot) = name.strip_prefix('.') else {
        return false;
    };
    if !after_dot.contains(".tmp.") {
        return false;
    }
    if after_dot.len() <= stem.len() {
        return false;
    }
    if !after_dot.is_char_boundary(stem.len()) {
        return false;
    }
    let prefix_ok = if cfg!(windows) {
        after_dot[..stem.len()].eq_ignore_ascii_case(stem)
    } else {
        &after_dot[..stem.len()] == stem
    };
    prefix_ok && after_dot.as_bytes().get(stem.len()) == Some(&b'-')
}

fn is_sibling_artifact_filename(name: &str, stem: &str) -> bool {
    if name.starts_with(MIGRATE_STAGING_PREFIX) || is_atomic_sibling_tmp_filename(name, stem) {
        return true;
    }
    for suffix in [
        "-meta.json",
        "-rules.json",
        "-ocr-queue.json",
        "-ocr-inflight.json",
        "-writer.lock",
        "-meta.lock",
        "-abandoned.marker",
    ] {
        if name.len() == stem.len() + suffix.len() && name.is_char_boundary(stem.len()) {
            let (lhs, rhs) = name.split_at(stem.len());
            let matched = if cfg!(windows) {
                lhs.eq_ignore_ascii_case(stem) && rhs.eq_ignore_ascii_case(suffix)
            } else {
                lhs == stem && rhs == suffix
            };
            if matched {
                return true;
            }
        }
    }
    false
}

/// 统计指定 `index_dir` 及其 3 个兄弟元数据/规则/OCR 缓存文件的落盘占用。
/// 缺失的文件按 0 字节计算，永不报错。
pub fn measure_storage_usage(index_dir: &Path) -> StorageUsage {
    let mut index_bytes = 0u64;
    if index_dir.is_dir() {
        for entry in WalkDir::new(index_dir).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file()
                && let Ok(meta) = entry.metadata()
            {
                index_bytes = index_bytes.saturating_add(meta.len());
            }
        }
    }

    let file_len = |p: PathBuf| -> u64 {
        std::fs::metadata(p)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .unwrap_or(0)
    };

    let meta_bytes = file_len(meta_sibling_path(index_dir));
    let rules_bytes = file_len(rules_sibling_path(index_dir));
    let ocr_queue_bytes = file_len(ocr_queue_sibling_path(index_dir));
    let total_bytes = index_bytes
        .saturating_add(meta_bytes)
        .saturating_add(rules_bytes)
        .saturating_add(ocr_queue_bytes);

    StorageUsage {
        total_bytes,
        index_bytes,
        meta_bytes,
        rules_bytes,
        ocr_queue_bytes,
    }
}

/// 向上查找 `path` 最近一个在磁盘上真实存在的祖先目录（如果 `path` 本身就是已存在
/// 的目录，则直接返回它）。当外接盘或网络盘断开时，连盘符根目录都不存在，返回 `None`。
fn nearest_existing_ancestor_dir(path: &Path) -> Option<PathBuf> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if let Ok(meta) = std::fs::metadata(p) {
            if meta.is_dir() {
                return Some(p.to_path_buf());
            }
            return None;
        }
        cur = p.parent();
    }
    None
}

/// 判断目标存储根目录当前是否可访问（用于检测外接盘拔出、路径变成普通文件等异常）。
///
/// - 目录本身存在且是目录 → `true`；
/// - 路径存在但不是目录（被同名普通文件占住）→ `false`；
/// - 目录尚未创建，但所在盘符/上级祖先目录可访问 → `true`；
/// - 连所在盘符或上级目录都不可访问（例如移动硬盘已拔出）→ `false`。
pub fn is_storage_location_available(storage_dir: &Path) -> bool {
    if storage_dir.as_os_str().is_empty() {
        return false;
    }
    if let Ok(meta) = std::fs::metadata(storage_dir) {
        return meta.is_dir();
    }
    nearest_existing_ancestor_dir(storage_dir).is_some()
}

/// 查询 `path` 所在卷的当前可用字节数（面向当前用户配额的可用空间）。
/// 若 `path` 尚未创建，会向上回溯到最近存在的祖先目录再查询；非 Windows 平台或
/// 路径所在卷不可访问时返回 `None`。
#[cfg(windows)]
pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::HSTRING;

    let probe = nearest_existing_ancestor_dir(path)?;
    let mut free_bytes_available = 0u64;
    let wide = HSTRING::from(probe.as_os_str());
    unsafe {
        GetDiskFreeSpaceExW(&wide, Some(&mut free_bytes_available), None, None).ok()?;
    }
    Some(free_bytes_available)
}

/// 查询 `path` 所在卷的当前可用字节数（非 Windows 平台返回 `None`）。
#[cfg(not(windows))]
pub fn available_disk_bytes(_path: &Path) -> Option<u64> {
    None
}

/// 从 `config.json`（固定位于默认数据目录）中严格读取可选的自定义 `storage_dir`。
///
/// - 配置文件不存在（`NotFound`）→ `Ok(None)`；
/// - 遇到并发写入瞬时文件锁冲突或半写 JSON 解析失败时，短退避重试 4 次 × 15ms；
/// - 重试后仍 I/O 失败或 JSON 损坏 → 返回 `Err`，供需要严格防回退的调用方识别。
pub fn try_read_configured_storage_dir(config_path: &Path) -> Result<Option<PathBuf>> {
    const RETRIES: usize = 4;
    const RETRY_DELAY: Duration = Duration::from_millis(15);

    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..=RETRIES {
        match std::fs::read(config_path) {
            Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(value) => {
                    let Some(field) = value.get("storage_dir") else {
                        return Ok(None);
                    };
                    if field.is_null() {
                        return Ok(None);
                    }
                    let Some(raw) = field.as_str() else {
                        bail!(tr!(
                            "配置文件 {} 中的 storage_dir 不是字符串",
                            config_path.display()
                        ));
                    };
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Ok(None);
                    }
                    return Ok(Some(PathBuf::from(trimmed)));
                }
                Err(err) => {
                    last_err = Some(
                        anyhow::Error::new(err)
                            .context(tr!("解析配置文件 JSON 失败: {}", config_path.display())),
                    );
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                last_err = Some(
                    anyhow::Error::new(err)
                        .context(tr!("读取配置文件失败: {}", config_path.display())),
                );
            }
        }
        if attempt < RETRIES {
            std::thread::sleep(RETRY_DELAY);
        }
    }
    Err(last_err.expect("重试循环至少记录一次错误"))
}

/// 从 `config.json`（固定位于默认数据目录）中读取可选的自定义 `storage_dir`。
/// 配置文件不存在、解析失败或字段为空白时返回 `None`（若文件存在但重试后仍读取/解析失败，记录告警日志）。
pub fn read_configured_storage_dir(config_path: &Path) -> Option<PathBuf> {
    match try_read_configured_storage_dir(config_path) {
        Ok(dir) => dir,
        Err(err) => {
            crate::diag::log_warn(
                "storage",
                tr!("读取存储目录配置失败（已短退避重试，回退默认路径）: {err:#}"),
            );
            None
        }
    }
}

/// 严格版索引目录解析：当 `config.json` 存在但因权限/损坏无法读取时返回 `Err`，
/// 防止调用方在配置读取异常时静默回退到系统盘新建第二份索引。
pub fn try_resolve_index_dir(default_data_dir: &Path) -> Result<PathBuf> {
    let config_path = default_data_dir.join("config.json");
    match try_read_configured_storage_dir(&config_path)? {
        Some(custom_storage) => Ok(custom_storage.join("index")),
        None => Ok(default_data_dir.join("index")),
    }
}

/// 桌面端、CLI、MCP 共用的索引目录解析规则：
/// 读 `default_data_dir/config.json` 里的 `storage_dir`；配置了自定义目录就返回
/// `<storage_dir>/index`（**绝不**因自定义盘暂时不可用而静默回退到默认盘，避免误在
/// 系统盘重建出第二份索引），未配置时返回 `<default_data_dir>/index`。
pub fn resolve_index_dir(default_data_dir: &Path) -> PathBuf {
    let config_path = default_data_dir.join("config.json");
    match read_configured_storage_dir(&config_path) {
        Some(custom_storage) => custom_storage.join("index"),
        None => default_data_dir.join("index"),
    }
}

/// 预计算并缓存索引产物路径的快速过滤器。
///
/// 避免遍历/补扫数万文件时反复对 `index_dir` 与不存在的兄弟文件（如 `-rules.json` /
/// `-ocr-queue.json`）调用 `std::fs::canonicalize()`，当 `index_dir` 与被扫描根目录
/// 完全不相交时直接 O(1) 短路跳过全部逐文件检查。
#[derive(Debug, Clone)]
pub(crate) struct StorageFilter {
    index_dir_norm: PathBuf,
    stem: String,
    storage_parent_norm: Option<PathBuf>,
}

impl StorageFilter {
    pub(crate) fn new(index_dir: &Path) -> Self {
        let index_dir_norm = best_effort_normalize(index_dir);
        let stem = index_stem(index_dir).to_string();
        let storage_parent_norm = index_dir_norm.parent().map(Path::to_path_buf);
        Self {
            index_dir_norm,
            stem,
            storage_parent_norm,
        }
    }

    /// 一次性判断 `root` 是否与当前索引存储目录（或其兄弟元数据文件）存在包含/重叠关系。
    pub(crate) fn overlaps_root(&self, root: &Path) -> bool {
        let root_norm = best_effort_normalize(root);
        if path_is_same_or_inside(&self.index_dir_norm, &root_norm)
            || path_is_same_or_inside(&root_norm, &self.index_dir_norm)
        {
            return true;
        }
        if let Some(sp) = &self.storage_parent_norm
            && (path_is_same_or_inside(sp, &root_norm) || path_is_same_or_inside(&root_norm, sp))
        {
            return true;
        }
        false
    }

    fn matches_normalized_target(&self, candidate: &Path) -> bool {
        if path_is_same_or_inside(candidate, &self.index_dir_norm) {
            return true;
        }
        if let Some(name) = candidate.file_name().and_then(|n| n.to_str())
            && is_sibling_artifact_filename(name, &self.stem)
            && let (Some(sp), Some(parent)) = (&self.storage_parent_norm, candidate.parent())
            && (lexical_same_path(parent, sp) || same_root_path(parent, sp))
        {
            return true;
        }
        false
    }

    /// 只看路径文字判断是否为索引自己的文件，不访问磁盘（文件可能刚被删掉）。
    pub(crate) fn is_own_file(&self, path: &Path) -> bool {
        self.matches_normalized_target(path)
    }

    /// 索引所在的那一层目录（正常路径零 I/O；Windows 下含 `~` 的 8.3 短名自动回退展开比对）。
    pub(crate) fn is_storage_dir(&self, path: &Path) -> bool {
        self.storage_parent_norm
            .as_ref()
            .is_some_and(|dir| path_is_same(path, dir))
    }

    /// 判断路径是否为当前索引存储产物；若路径是符号链接，先 `canonicalize()` 展开后再比对，
    /// 防止攻击者用任意文件名的软链指向 `index-ocr-queue.json` 等兄弟文件绕过文件名短路。
    pub(crate) fn is_artifact(&self, path: &Path) -> bool {
        if self.matches_normalized_target(path) {
            return true;
        }
        if crate::cloud::is_symlink_path(path)
            && let Ok(canon) = path.canonicalize()
            && self.matches_normalized_target(&canon)
        {
            return true;
        }
        let norm = best_effort_normalize(path);
        self.matches_normalized_target(&norm)
    }
}

/// 判断给定路径是否属于当前 `index_dir` 自身的存储产物（`index/` 目录及其内部文件、
/// `<stem>-meta.json`、`<stem>-rules.json`、`<stem>-ocr-queue.json`、锁文件、原子写
/// `.{stem}-*.tmp.*` 临时文件、废弃标记以及指向上述产物的符号链接）。
pub fn is_storage_artifact(path: &Path, index_dir: &Path) -> bool {
    StorageFilter::new(index_dir).is_artifact(path)
}

fn is_tantivy_lock_file(name: &str) -> bool {
    name.starts_with(".tantivy-") && name.ends_with(".lock")
}

/// 递归复制索引目录，跳过 tantivy 的瞬态 `.tantivy-*.lock` 锁文件，返回累计复制字节数。
/// - 若提供了 `active_generation`，先校验代际标识合法性，仅复制 `generations/<active_generation>`；
/// - 若 `active_generation == None`（旧版平铺索引），自动跳过 `generations` 子目录，防止把残留失败暂存代际一并迁走。
fn copy_index_dir_recursive(
    src: &Path,
    dst: &Path,
    active_generation: Option<&str>,
) -> Result<u64> {
    if let Some(gen_id) = active_generation {
        if !is_safe_generation_id(gen_id) {
            bail!(tr!("源索引元数据中的代际标识非法: {gen_id:?}"));
        }
        let src_gen = crate::meta::generation_dir(src, gen_id);
        if !src_gen.is_dir() {
            bail!(tr!(
                "源索引激活代际目录不存在，校验失败: {}",
                src_gen.display()
            ));
        }
        let dst_gen = crate::meta::generation_dir(dst, gen_id);
        return copy_single_tantivy_tree(&src_gen, &dst_gen, false);
    }
    copy_single_tantivy_tree(src, dst, true)
}

fn copy_single_tantivy_tree(src: &Path, dst: &Path, skip_generations_subdir: bool) -> Result<u64> {
    std::fs::create_dir_all(dst)
        .with_context(|| tr!("创建目标索引暂存目录失败: {}", dst.display()))?;
    let mut copied = 0u64;
    let walker = WalkDir::new(src)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            !(skip_generations_subdir
                && e.depth() == 1
                && e.file_name().to_string_lossy() == crate::meta::GENERATIONS_SUBDIR)
        });
    for entry in walker {
        let entry = entry.with_context(|| tr!("读取源索引目录失败: {}", src.display()))?;
        let rel = entry
            .path()
            .strip_prefix(src)
            .context(crate::i18n::tr_str("计算索引子路径失败"))?;
        if let Some(name) = entry.file_name().to_str()
            && is_tantivy_lock_file(name)
        {
            continue;
        }
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target)
                .with_context(|| tr!("创建子目录失败: {}", target.display()))?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let n = std::fs::copy(entry.path(), &target).with_context(|| {
                tr!(
                    "复制索引文件失败: {} -> {}",
                    entry.path().display(),
                    target.display()
                )
            })?;
            copied = copied.saturating_add(n);
        }
    }
    Ok(copied)
}

fn cleanup_sibling_atomic_tmps(index_dir: &Path, warnings: &mut Vec<String>) {
    let stem = index_stem(index_dir);
    let Some(parent) = index_dir.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        if let Some(name) = entry.file_name().to_str()
            && is_atomic_sibling_tmp_filename(name, stem)
            && let Err(err) = std::fs::remove_file(entry.path())
        {
            warnings.push(format!("{}: {err}", entry.path().display()));
        }
    }
}

fn dir_has_entries(dir: &Path) -> Result<bool> {
    if !dir.exists() {
        return Ok(false);
    }
    if !dir.is_dir() {
        return Ok(true);
    }
    let mut entries =
        std::fs::read_dir(dir).with_context(|| tr!("读取目录失败: {}", dir.display()))?;
    Ok(entries.next().transpose()?.is_some())
}

fn cleanup_paths_best_effort(dirs: &[PathBuf], files: &[PathBuf]) {
    for f in files {
        let _ = std::fs::remove_file(f);
    }
    for d in dirs {
        if d.exists() {
            let _ = remove_dir_all_retrying(d);
        }
    }
}

fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// 将索引及全部兄弟状态文件（`index/`、`index-meta.json`、`index-rules.json`、
/// `index-ocr-queue.json`）安全复制到新的 `new_index_dir` 并完成可读性校验。
///
/// **安全不变量**：
/// 1. 本函数**绝不删除或修改** `old_index_dir` 及其兄弟文件；
/// 2. 先复制到目标存储目录内的 `.dowse-migrate-*` 暂存路径，全部复制成功后再同卷
///    原子 rename 就位；
/// 3. 若源位置存在有效索引，则在目标位置用只读 [`crate::Searcher::open`] 校验可正常
///    打开，且 `registered_roots` 与文档数与源索引一致；
/// 4. 上述任意一步失败时自动清理本次在目标目录创建的所有暂存/正式产物并返回 `Err`，
///    原索引保持完好无损。
///
/// 调用方应在此函数返回 `Ok` 之后，按顺序完成：
/// 1. 原子更新 `config.json` 指向新存储目录；
/// 2. 驱逐旧 `OcrQueue` 单例（[`crate::OcrQueue::evict`]）并替换/释放旧 `Searcher`；
/// 3. 调用 [`cleanup_old_storage`] 尽力清理旧位置文件。
pub fn migrate_storage_files(
    old_index_dir: &Path,
    new_index_dir: &Path,
) -> Result<MigrationOutcome> {
    if same_root_path(old_index_dir, new_index_dir) {
        bail!(crate::i18n::tr_str(
            "目标存储位置与当前存储位置相同，无需迁移"
        ));
    }
    let Some(new_storage_dir) = new_index_dir.parent() else {
        bail!(tr!("无效的目标存储路径: {}", new_index_dir.display()));
    };
    if new_storage_dir.as_os_str().is_empty() {
        bail!(tr!("无效的目标存储路径: {}", new_index_dir.display()));
    }
    if path_is_same_or_inside(new_storage_dir, old_index_dir)
        || path_is_same_or_inside(old_index_dir, new_index_dir)
    {
        bail!(crate::i18n::tr_str(
            "不能将索引迁移到当前索引目录内部或重叠嵌套路径"
        ));
    }

    // 0. 获取源索引排他写入锁（若源父目录已存在），防止迁移复制期间后台监听或重建并发写入。
    let _old_writer_lock = if old_index_dir.parent().is_some_and(Path::exists) {
        Some(acquire_writer_lock(old_index_dir)?)
    } else {
        None
    };

    // 1. 确保目标存储目录存在且可写，并获取目标侧排他写入锁。
    std::fs::create_dir_all(new_storage_dir)
        .with_context(|| tr!("无法创建目标存储目录: {}", new_storage_dir.display()))?;
    let probe_path = new_storage_dir.join(format!("{MIGRATE_STAGING_PREFIX}probe"));
    std::fs::write(&probe_path, b"dowse")
        .with_context(|| tr!("目标目录不可写: {}", new_storage_dir.display()))?;
    let _ = std::fs::remove_file(&probe_path);

    let _new_writer_lock = acquire_writer_lock(new_index_dir)?;

    // 2. 自愈检测：若目标位置存在上次迁出时因外部只读句柄占用留下的 `<stem>-abandoned.marker`
    //    且当前并无活跃 `<stem>-meta.json`，先自动重试清扫残留旧目录并移除 marker（RED-IDX-06）。
    let new_meta = meta_sibling_path(new_index_dir);
    let new_abandoned_marker = abandoned_marker_sibling_path(new_index_dir);
    if new_abandoned_marker.exists() && !new_meta.exists() {
        if new_index_dir.exists() {
            remove_dir_all_retrying(new_index_dir).with_context(|| {
                tr!("目标目录残留上次迁出未释放的旧索引文件且仍被外部进程（如 MCP）占用，请关闭占用进程后重试: {}", new_index_dir.display())
            })?;
        }
        let mut ignored = Vec::new();
        cleanup_sibling_atomic_tmps(new_index_dir, &mut ignored);
        let _ = std::fs::remove_file(rules_sibling_path(new_index_dir));
        let _ = std::fs::remove_file(ocr_queue_sibling_path(new_index_dir));
        let _ = std::fs::remove_file(ocr_inflight_sibling_path(new_index_dir));
        let _ = std::fs::remove_file(&new_abandoned_marker);
    }

    // 拒绝覆盖目标位置已有活跃索引，避免静默抹掉另一份现存数据。
    if dir_has_entries(new_index_dir)? || new_meta.exists() {
        bail!(tr!(
            "目标目录已存在索引数据（{}），请选择空白目录或先手动清理后再迁移",
            new_storage_dir.display()
        ));
    }

    // 3. 空间检查：目标卷剩余空间须覆盖源索引总占用 + 安全余量。
    let usage = measure_storage_usage(old_index_dir);
    let required = usage
        .total_bytes
        .saturating_add(MIN_FREE_SPACE_MARGIN_BYTES);
    if let Some(free) = available_disk_bytes(new_storage_dir)
        && free < required
    {
        bail!(tr!(
            "目标磁盘可用空间不足（需要至少 {}，当前剩余 {}）",
            format_bytes_human(required),
            format_bytes_human(free)
        ));
    }

    // 4. 采集源侧校验基线（用 `?` 传播元数据 I/O 错误，校验代际标识，不静默吞错）。
    let old_meta_state = inspect_index_meta(old_index_dir)?;
    let old_loaded_meta = match &old_meta_state {
        IndexMetaState::Missing => None,
        IndexMetaState::Valid(_) | IndexMetaState::NeedsRebuild => Some(
            crate::meta::load_meta(old_index_dir)
                .context(crate::i18n::tr_str("源索引元数据校验失败"))?,
        ),
    };
    if let Some(ref m) = old_loaded_meta
        && let Some(ref gen_id) = m.active_generation
        && !is_safe_generation_id(gen_id)
    {
        bail!(tr!(
            "源索引元数据中的代际标识非法，迁移校验失败: {gen_id:?}"
        ));
    }
    let old_active_generation = old_loaded_meta
        .as_ref()
        .and_then(|m| m.active_generation.clone());
    let old_valid_roots = match old_meta_state {
        IndexMetaState::Valid(roots) => Some(roots),
        IndexMetaState::NeedsRebuild => {
            if let Some(ref m) = old_loaded_meta
                && m.schema_version == crate::meta::SCHEMA_VERSION
            {
                bail!(tr!(
                    "源索引目录损坏（缺少有效的 Tantivy 元数据文件），迁移校验失败: {}",
                    old_index_dir.display()
                ));
            }
            None
        }
        IndexMetaState::Missing => None,
    };
    let old_doc_count = if old_valid_roots.is_some() {
        Some(
            crate::Searcher::open(old_index_dir)
                .context(crate::i18n::tr_str("源索引打开校验失败"))?
                .num_docs(),
        )
    } else {
        None
    };

    let old_meta = meta_sibling_path(old_index_dir);
    let old_rules = rules_sibling_path(old_index_dir);
    let old_ocr = ocr_queue_sibling_path(old_index_dir);

    let new_rules = rules_sibling_path(new_index_dir);
    let new_ocr = ocr_queue_sibling_path(new_index_dir);

    let stage_index = new_storage_dir.join(format!("{MIGRATE_STAGING_PREFIX}index"));
    let stage_meta = new_storage_dir.join(format!("{MIGRATE_STAGING_PREFIX}meta.json"));
    let stage_rules = new_storage_dir.join(format!("{MIGRATE_STAGING_PREFIX}rules.json"));
    let stage_ocr = new_storage_dir.join(format!("{MIGRATE_STAGING_PREFIX}ocr-queue.json"));

    // 清理可能残留的上次异常中断暂存。
    cleanup_paths_best_effort(
        std::slice::from_ref(&stage_index),
        &[stage_meta.clone(), stage_rules.clone(), stage_ocr.clone()],
    );

    let mut created_dirs = Vec::new();
    let mut created_files = Vec::new();
    let mut copied_bytes = 0u64;

    let copy_and_verify = (|| -> Result<bool> {
        let mut has_staged_index = false;
        if old_index_dir.is_dir() {
            created_dirs.push(stage_index.clone());
            copied_bytes = copied_bytes.saturating_add(copy_index_dir_recursive(
                old_index_dir,
                &stage_index,
                old_active_generation.as_deref(),
            )?);
            has_staged_index = true;
        }

        let mut staged_siblings: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (src, stage, dest) in [
            (&old_meta, &stage_meta, &new_meta),
            (&old_rules, &stage_rules, &new_rules),
            (&old_ocr, &stage_ocr, &new_ocr),
        ] {
            if src.is_file() {
                created_files.push(stage.clone());
                let n = std::fs::copy(src, stage).with_context(|| {
                    tr!(
                        "复制索引状态文件失败: {} -> {}",
                        src.display(),
                        stage.display()
                    )
                })?;
                copied_bytes = copied_bytes.saturating_add(n);
                staged_siblings.push((stage.clone(), dest.clone()));
            }
        }

        // 同卷原子 rename 就位。
        if has_staged_index {
            if new_index_dir.exists() {
                // 前面已校验空目录，若存在空壳先移除再 rename，避免 Windows rename 失败。
                let _ = std::fs::remove_dir(new_index_dir);
            }
            std::fs::rename(&stage_index, new_index_dir).with_context(|| {
                tr!(
                    "提交目标索引目录失败: {} -> {}",
                    stage_index.display(),
                    new_index_dir.display()
                )
            })?;
            created_dirs.push(new_index_dir.to_path_buf());
        }

        for (stage, dest) in staged_siblings {
            if dest.exists() {
                let _ = std::fs::remove_file(&dest);
            }
            std::fs::rename(&stage, &dest).with_context(|| {
                tr!(
                    "提交目标状态文件失败: {} -> {}",
                    stage.display(),
                    dest.display()
                )
            })?;
            created_files.push(dest);
        }

        // 校验阶段：源有有效索引时，必须在目标位置成功打开并核对根列表与文档数。
        if let Some(expected_roots) = old_valid_roots.as_ref() {
            let new_roots = crate::meta::registered_roots(new_index_dir)
                .context(crate::i18n::tr_str("目标索引元数据校验失败"))?;
            if new_roots.len() != expected_roots.len()
                || !new_roots
                    .iter()
                    .zip(expected_roots.iter())
                    .all(|(a, b)| same_root_path(a, b))
            {
                bail!(crate::i18n::tr_str("目标索引根目录列表与源索引不一致"));
            }
            let searcher = crate::Searcher::open(new_index_dir)
                .context(crate::i18n::tr_str("目标索引打开校验失败"))?;
            if let Some(expected_docs) = old_doc_count
                && searcher.num_docs() != expected_docs
            {
                bail!(tr!(
                    "目标索引文档数校验不一致（期望 {}，实际 {}）",
                    expected_docs,
                    searcher.num_docs()
                ));
            }
            Ok(true)
        } else {
            Ok(false)
        }
    })();

    match copy_and_verify {
        Ok(had_existing_index) => Ok(MigrationOutcome {
            old_index_dir: old_index_dir.to_path_buf(),
            new_index_dir: new_index_dir.to_path_buf(),
            copied_bytes,
            had_existing_index,
        }),
        Err(err) => {
            cleanup_paths_best_effort(&created_dirs, &created_files);
            Err(err)
        }
    }
}

/// 切换配置并释放旧句柄后，尽力清理旧位置的索引目录和兄弟状态/临时文件。
///
/// 先删除兄弟 JSON 与 `.{stem}-*.tmp.*`，再删除 `old_index_dir`；若 `old_index_dir`
/// 因外部 CLI/MCP 进程仍持有 mmap 句柄而暂时无法删除，在旁写入 `<old_stem>-abandoned.marker`
/// 以便日后句柄释放回迁该位置时自动清理自愈（RED-IDX-06）。
pub fn cleanup_old_storage(old_index_dir: &Path) -> Option<String> {
    let mut warnings = Vec::new();
    for sibling in [
        meta_sibling_path(old_index_dir),
        rules_sibling_path(old_index_dir),
        ocr_queue_sibling_path(old_index_dir),
        ocr_inflight_sibling_path(old_index_dir),
    ] {
        if sibling.exists()
            && let Err(err) = std::fs::remove_file(&sibling)
        {
            warnings.push(format!("{}: {err}", sibling.display()));
        }
    }
    cleanup_sibling_atomic_tmps(old_index_dir, &mut warnings);
    for lock_sibling in [
        writer_lock_sibling_path(old_index_dir),
        meta_lock_sibling_path(old_index_dir),
    ] {
        if lock_sibling.exists() {
            let _ = std::fs::remove_file(&lock_sibling);
        }
    }

    let marker = abandoned_marker_sibling_path(old_index_dir);
    if old_index_dir.exists() {
        match remove_dir_all_retrying(old_index_dir) {
            Ok(()) => {
                let _ = std::fs::remove_file(&marker);
            }
            Err(err) => {
                let _ = std::fs::write(&marker, b"");
                warnings.push(format!("{}: {err}", old_index_dir.display()));
            }
        }
    } else {
        let _ = std::fs::remove_file(&marker);
    }

    if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{IndexRules, load_rules, save_rules};

    #[test]
    fn measure_storage_usage_covers_index_and_all_siblings() -> Result<()> {
        let storage = tempfile::tempdir()?;
        let index_dir = storage.path().join("index");
        let docs = tempfile::Builder::new().prefix("dowse-docs-").tempdir()?;
        std::fs::write(docs.path().join("hello.md"), "hello storage usage")?;

        crate::rebuild_index(&index_dir, docs.path())?;
        save_rules(&index_dir, &IndexRules::default())?;

        let usage = measure_storage_usage(&index_dir);
        assert!(usage.index_bytes > 0);
        assert!(usage.meta_bytes > 0);
        assert!(usage.rules_bytes > 0);
        assert!(usage.ocr_queue_bytes > 0);
        assert_eq!(
            usage.total_bytes,
            usage.index_bytes + usage.meta_bytes + usage.rules_bytes + usage.ocr_queue_bytes
        );
        Ok(())
    }

    #[test]
    fn resolve_index_dir_follows_config_storage_dir() -> Result<()> {
        let default_data = tempfile::tempdir()?;
        assert_eq!(
            resolve_index_dir(default_data.path()),
            default_data.path().join("index")
        );

        let custom = tempfile::tempdir()?;
        let cfg = serde_json::json!({
            "storage_dir": custom.path().to_string_lossy(),
        });
        std::fs::write(
            default_data.path().join("config.json"),
            serde_json::to_vec(&cfg)?,
        )?;
        assert_eq!(
            resolve_index_dir(default_data.path()),
            custom.path().join("index")
        );
        Ok(())
    }

    #[test]
    fn is_storage_artifact_matches_index_siblings_and_staging() {
        let storage = tempfile::tempdir().unwrap();
        let index_dir = storage.path().join("index");
        assert!(is_storage_artifact(&index_dir, &index_dir));
        assert!(is_storage_artifact(
            &index_dir.join("meta.json"),
            &index_dir
        ));
        assert!(is_storage_artifact(
            &storage.path().join("index-meta.json"),
            &index_dir
        ));
        assert!(is_storage_artifact(
            &storage.path().join("index-rules.json"),
            &index_dir
        ));
        assert!(is_storage_artifact(
            &storage.path().join("index-ocr-queue.json"),
            &index_dir
        ));
        assert!(is_storage_artifact(
            &storage.path().join("index-ocr-inflight.json"),
            &index_dir
        ));
        assert!(is_storage_artifact(
            &storage.path().join(".dowse-migrate-index"),
            &index_dir
        ));
        assert!(!is_storage_artifact(
            &storage.path().join("user-note.md"),
            &index_dir
        ));
    }

    #[test]
    fn migrate_storage_files_copies_verifies_and_cleans_up_cleanly() -> Result<()> {
        let old_storage = tempfile::tempdir()?;
        let new_storage = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-mig-").tempdir()?;
        std::fs::write(docs.path().join("note.md"), "unique_migration_token_alpha")?;

        let old_index = old_storage.path().join("index");
        let new_index = new_storage.path().join("index");

        let custom_rules = IndexRules {
            max_file_mb: 42,
            ..IndexRules::default()
        };
        save_rules(&old_index, &custom_rules)?;
        crate::rebuild_index(&old_index, docs.path())?;

        let outcome = migrate_storage_files(&old_index, &new_index)?;
        assert!(outcome.had_existing_index);
        assert!(outcome.copied_bytes > 0);

        // 迁移后源索引仍完整存在（由调用方切换配置后再清理）。
        assert!(old_index.is_dir());
        assert!(meta_sibling_path(&old_index).is_file());

        // 目标位置所有 4 项产物均到位且可正常搜索。
        let searcher = crate::Searcher::open(&new_index)?;
        assert_eq!(searcher.num_docs(), 1);
        assert_eq!(
            searcher.search("unique_migration_token_alpha", 10)?.len(),
            1
        );
        assert_eq!(load_rules(&new_index).max_file_mb, 42);
        assert!(ocr_queue_sibling_path(&new_index).is_file());
        drop(searcher);

        // 调用方清理旧位置。
        crate::OcrQueue::evict(&old_index);
        let warning = cleanup_old_storage(&old_index);
        assert!(warning.is_none(), "unexpected cleanup warning: {warning:?}");
        assert!(!old_index.exists());
        assert!(!meta_sibling_path(&old_index).exists());
        assert!(!rules_sibling_path(&old_index).exists());
        assert!(!ocr_queue_sibling_path(&old_index).exists());
        Ok(())
    }

    #[test]
    fn migrate_storage_files_rejects_same_nested_and_nonempty_target() -> Result<()> {
        let old_storage = tempfile::tempdir()?;
        let old_index = old_storage.path().join("index");
        let docs = tempfile::Builder::new().prefix("dowse-rej-").tempdir()?;
        std::fs::write(docs.path().join("a.txt"), "hello")?;
        crate::rebuild_index(&old_index, docs.path())?;

        // 同路径拒绝。
        assert!(migrate_storage_files(&old_index, &old_index).is_err());

        // 目标位于源索引目录内部拒绝。
        let inside = old_index.join("nested").join("index");
        assert!(migrate_storage_files(&old_index, &inside).is_err());

        // 目标已存在索引拒绝，不覆盖。
        let occupied = tempfile::tempdir()?;
        let occupied_index = occupied.path().join("index");
        std::fs::create_dir_all(&occupied_index)?;
        std::fs::write(occupied_index.join("sentinel.txt"), "keep me")?;
        assert!(migrate_storage_files(&old_index, &occupied_index).is_err());
        assert!(occupied_index.join("sentinel.txt").is_file());
        Ok(())
    }

    #[test]
    fn migrate_storage_files_allows_empty_source_for_pre_index_switch() -> Result<()> {
        let old_storage = tempfile::tempdir()?;
        let new_storage = tempfile::tempdir()?;
        let old_index = old_storage.path().join("index");
        let new_index = new_storage.path().join("index");

        let outcome = migrate_storage_files(&old_index, &new_index)?;
        assert!(!outcome.had_existing_index);
        assert_eq!(outcome.copied_bytes, 0);
        Ok(())
    }

    #[test]
    fn migrate_storage_files_rolls_back_target_on_corrupt_source_index() -> Result<()> {
        let old_storage = tempfile::tempdir()?;
        let new_storage = tempfile::tempdir()?;
        let old_index = old_storage.path().join("index");
        let new_index = new_storage.path().join("index");
        let docs = tempfile::Builder::new()
            .prefix("dowse-corrupt-")
            .tempdir()?;
        std::fs::write(docs.path().join("a.txt"), "hello")?;

        // 写一份合法的 meta.json，但故意让 index/ 缺少 tantivy 的 meta.json，触发目标侧打开校验失败。
        std::fs::create_dir_all(&old_index)?;
        std::fs::write(old_index.join("garbage.bin"), b"not a tantivy index")?;
        let fake_meta = serde_json::json!({
            "schema_version": crate::meta::SCHEMA_VERSION,
            "roots": [docs.path()],
        });
        std::fs::write(
            meta_sibling_path(&old_index),
            serde_json::to_vec(&fake_meta)?,
        )?;

        let err = migrate_storage_files(&old_index, &new_index)
            .expect_err("损坏索引应在目标校验阶段失败并回滚");
        assert!(err.to_string().contains("校验"));
        // 目标被完全回滚，源完好无损。
        assert!(!new_index.exists());
        assert!(!meta_sibling_path(&new_index).exists());
        assert!(old_index.join("garbage.bin").is_file());
        Ok(())
    }

    #[test]
    fn storage_filter_short_circuits_disjoint_roots_and_catches_nested_artifacts() -> Result<()> {
        let root_a = tempfile::tempdir()?;
        let storage = tempfile::tempdir()?;
        let disjoint_index = storage.path().join("index");
        let filter = StorageFilter::new(&disjoint_index);
        assert!(!filter.overlaps_root(root_a.path()));

        let nested_index = root_a.path().join("dowse-data").join("index");
        let nested_filter = StorageFilter::new(&nested_index);
        assert!(nested_filter.overlaps_root(root_a.path()));
        assert!(nested_filter.is_artifact(&nested_index.join("seg.term")));
        assert!(nested_filter.is_artifact(&meta_sibling_path(&nested_index)));
        assert!(nested_filter.is_artifact(&rules_sibling_path(&nested_index)));
        assert!(nested_filter.is_artifact(&ocr_queue_sibling_path(&nested_index)));
        assert!(
            nested_filter.is_artifact(&root_a.path().join("dowse-data").join(".dowse-migrate-123"))
        );
        assert!(!nested_filter.is_artifact(&root_a.path().join("notes.md")));
        Ok(())
    }

    #[test]
    fn rebuild_inside_indexed_root_never_self_indexes_storage_artifacts() -> Result<()> {
        let root = tempfile::Builder::new().prefix("dowse-self-").tempdir()?;
        std::fs::write(root.path().join("real-doc.md"), "unique_real_user_doc")?;
        let storage = root.path().join("dowse-storage");
        let index_dir = storage.join("index");
        save_rules(&index_dir, &IndexRules::default())?;

        // 首次构建后 storage 下会生成 index/、index-meta.json、index-rules.json、
        // index-ocr-queue.json；第二次重建时这些 JSON/索引文件已存在，也不得被收录。
        let first = crate::rebuild_index(&index_dir, root.path())?;
        assert_eq!(first.indexed, 1);

        let second = crate::rebuild_index(&index_dir, root.path())?;
        assert_eq!(second.indexed, 1);
        let searcher = crate::Searcher::open(&index_dir)?;
        assert_eq!(searcher.num_docs(), 1);
        assert_eq!(searcher.search("unique_real_user_doc", 10)?.len(), 1);
        assert_eq!(searcher.search("schema_version", 10)?.len(), 0);
        Ok(())
    }

    #[test]
    fn abandoned_storage_marker_self_heals_on_return_migration_without_overwriting_active_index()
    -> Result<()> {
        let storage_c = tempfile::tempdir()?;
        let storage_d = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-heal-").tempdir()?;
        std::fs::write(docs.path().join("doc.md"), "self_healing_migration_token")?;

        let index_c = storage_c.path().join("index");
        let index_d = storage_d.path().join("index");

        // 1) 在 C 建立初始索引并迁往 D。
        crate::rebuild_index(&index_c, docs.path())?;
        migrate_storage_files(&index_c, &index_d)?;
        crate::OcrQueue::evict(&index_c);

        // 2) 模拟第一次迁出清理时，C 的兄弟 JSON 已被删掉，但 index/ 目录因外部只读句柄暂未删净，留下 abandoned.marker。
        std::fs::remove_file(meta_sibling_path(&index_c))?;
        let _ = std::fs::remove_file(rules_sibling_path(&index_c));
        let _ = std::fs::remove_file(ocr_queue_sibling_path(&index_c));
        std::fs::write(abandoned_marker_sibling_path(&index_c), b"")?;
        assert!(dir_has_entries(&index_c)?);

        // 3) 外部句柄已释放后用户点击"恢复默认位置"（从 D 回迁到 C）：自动清扫残留目录与 marker 并成功回迁！
        let back = migrate_storage_files(&index_d, &index_c)?;
        assert!(back.had_existing_index);
        assert!(!abandoned_marker_sibling_path(&index_c).exists());
        let searcher = crate::Searcher::open(&index_c)?;
        assert_eq!(
            searcher.search("self_healing_migration_token", 10)?.len(),
            1
        );
        drop(searcher);

        // 4) 若目标位置同时有活跃 meta.json，即便残留了 marker 也绝不误删现存活跃索引。
        std::fs::write(abandoned_marker_sibling_path(&index_c), b"")?;
        assert!(migrate_storage_files(&index_d, &index_c).is_err());
        assert!(meta_sibling_path(&index_c).is_file());
        Ok(())
    }

    #[test]
    fn storage_artifact_catches_atomic_tmp_lock_marker_and_junction_and_config_retry() -> Result<()>
    {
        let root = tempfile::tempdir()?;
        let storage = root.path().join("dowse-data");
        std::fs::create_dir_all(&storage)?;
        let index_dir = storage.join("index");
        std::fs::create_dir_all(&index_dir)?;

        for artifact_name in [
            ".index-meta.json.tmp.1234.0",
            ".index-ocr-queue.json.tmp.1234.1",
            ".index-rules.json.tmp.1234.2",
            "index-writer.lock",
            "index-meta.lock",
            "index-abandoned.marker",
        ] {
            let p = storage.join(artifact_name);
            assert!(
                is_storage_artifact(&p, &index_dir),
                "artifact {artifact_name} must be excluded"
            );
        }

        #[cfg(windows)]
        {
            let junction_to_index = root.path().join("linked_storage_dir");
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction_to_index)
                .arg(&index_dir)
                .output()?;
            assert!(out.status.success());
            assert!(
                is_storage_artifact(&junction_to_index, &index_dir),
                "指向 index_dir 的联接点必须被识别为存储产物"
            );
        }

        // try_resolve_index_dir 在 config.json 缺失时返回默认路径，在 JSON 损坏时显式返回 Err。
        let data_dir = tempfile::tempdir()?;
        assert_eq!(
            try_resolve_index_dir(data_dir.path())?,
            data_dir.path().join("index")
        );
        std::fs::write(data_dir.path().join("config.json"), b"{corrupt")?;
        assert!(try_resolve_index_dir(data_dir.path()).is_err());
        assert_eq!(
            resolve_index_dir(data_dir.path()),
            data_dir.path().join("index")
        );
        Ok(())
    }

    #[test]
    fn storage_filter_matches_own_files_and_storage_dir_including_8dot3() {
        let index_dir = Path::new(r"C:\Program Files\DowseProbe\index");
        let filter = StorageFilter::new(index_dir);
        assert!(filter.is_storage_dir(Path::new(r"C:\Program Files\DowseProbe")));
        assert!(filter.is_storage_dir(Path::new(r"\\?\c:\program files\dowseprobe")));
        assert!(!filter.is_storage_dir(Path::new(r"C:\Program Files\DowseProbe2")));
        assert!(filter.is_own_file(Path::new(r"C:\Program Files\DowseProbe\index\meta.json")));
        assert!(filter.is_own_file(Path::new(r"C:\Program Files\DowseProbe\index-meta.json")));
        assert!(!filter.is_own_file(Path::new(r"C:\Program Files\DowseProbe\notes.md")));

        #[cfg(windows)]
        if let Ok(expanded) = Path::new(r"C:\PROGRA~1").canonicalize() {
            let short_index = Path::new(r"C:\PROGRA~1\DowseProbe\index");
            let long_parent = expanded.join("DowseProbe");
            let long_filter = StorageFilter::new(&long_parent.join("index"));
            assert!(long_filter.is_storage_dir(Path::new(r"C:\PROGRA~1\DowseProbe")));
            assert!(long_filter.is_own_file(&short_index.join("meta.json")));
            assert!(long_filter.is_own_file(Path::new(r"C:\PROGRA~1\DowseProbe\index-meta.json")));
        }
    }
}
