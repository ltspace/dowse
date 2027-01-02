//! 全量重建索引（[`rebuild_index`]/[`rebuild_index_with_progress`]）：在独立的
//! 暂存代际目录（`<index_dir>/generations/<gen_id>`）内构建新索引、校验可读后
//! 借由原子替换 `meta.json` 一次性激活生效，不再先删现役索引目录（Issue #52）。
//! 按卷能力选文件枚举方式（MFT 快速枚举或 walkdir 遍历）、逐个文件抽取内容建
//! 文档；也提供文本/图片文档的建文档逻辑（[`add_file_document_with`] 等），供增量更新
//! （`updater.rs`）复用，保证全量重建和增量更新写进索引的字段完全一致。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use tantivy::schema::Value;
use tantivy::{Index, IndexWriter, TantivyDocument, doc};

use crate::cursor::{UsnCursor, VolumeKey};
use crate::extract::{extract_text_with, is_extractable_with};
use crate::media::{media_kind, parent_dirs_text};
use crate::meta::{
    IndexMeta, SCHEMA_VERSION, cleanup_stale_generations, generation_dir, save_meta,
};
use crate::ocr;
use crate::ocr_queue::OcrQueue;
use crate::volume::{self, RootCapability};
use crate::{Fields, build_schema, register_tokenizers};

static GENERATION_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_generation_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = GENERATION_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("gen-{millis}-{}-{seq}", std::process::id())
}

/// 一次重建索引的统计结果，CLI 拿去打报告。
#[derive(Debug, Clone, Copy)]
pub struct IndexStats {
    /// 成功抽取内容并写入索引的文件数。
    pub indexed: usize,
    /// 被跳过的文件数（无法抽取、读取失败、或不在收录范围内）。含下面
    /// `skipped_oversize` 那部分——超限跳过是"被跳过"的一个子类，不另算。
    pub skipped: usize,
    /// `skipped` 里因**单文件体积超过规则上限**而被跳过的文件数，单独拎出来
    /// 计数好让 CLI 报告/`dowse status` 把"这些文件是被体积上限挡住的、不是
    /// 内容有问题"这件事显式讲清楚（规则上限见 `rules` 模块）。
    pub skipped_oversize: usize,
    /// 本次重建的总耗时（秒）。
    pub seconds: f64,
}

/// [`add_file_document_with`] 的结果：收录、跳过（无可索引文本）、或因体积超限跳过。
/// 把"因体积超限"从普通跳过里拆出来，好让上层单独计数（[`IndexStats::skipped_oversize`]）。
pub(crate) enum AddOutcome {
    /// 抽到内容并写入了索引。
    Indexed,
    /// 没有可索引文本（不支持的格式/损坏/空文件等），跳过。
    Skipped,
    /// 本应可抽取，但单文件体积超过规则上限，跳过。
    SkippedOversize,
}

/// 全量重建索引期间的进度汇报节奏：每处理这么多个文件（收录 + 跳过一起算）
/// 才回调一次，不是逐文件都报——浮窗那头要把这个数字实时刷到界面上，逐文件
/// 报在几十万文件的目录上会把 Tauri 的事件 IPC 打爆。CLI 在这个基础上再自己
/// 降频到每千个文件打一行（是 PROGRESS_INTERVAL 的整数倍），两端共用同一处
/// 回调，只是各自选了不同的上报/打印间隔，逻辑不重复一份。
pub(crate) const PROGRESS_INTERVAL: usize = 50;

/// 扫描文件列表阶段的进度汇报节奏：扫描只做目录遍历，不打开文件内容，节奏比
/// 收录阶段粗一些，但足以让几十万文件的目录在进入逐文件抽取前就持续看到数字上涨。
pub(crate) const SCAN_PROGRESS_INTERVAL: usize = 200;

/// 索引构建期间所处的真实阶段。
///
/// 以前 UI 在扫描、提交、段合并三段空白期里数字完全冻结，用户无从判断程序是
/// 正常在干活还是卡死（Issue #71）。显式拆成 4 个阶段后，上层可以如实展示当前
/// 环节，而不用画虚假进度条。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStage {
    /// 正在枚举目录树（MFT 快速枚举或 walkdir 遍历），`total` 尚未知。
    Scanning,
    /// 正在逐文件抽取文本并写入缓冲，`total` 通常为本次待处理文件总数。
    Indexing,
    /// 所有文件已送入缓冲，正在落盘 OCR 队列并提交 tantivy 事务。
    Committing,
    /// 正在等待 tantivy 后台段合并线程结束以释放文件句柄。
    Merging,
}

impl IndexStage {
    /// 跨 IPC / JSON 使用的稳定小写阶段标识。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scanning => "scanning",
            Self::Indexing => "indexing",
            Self::Committing => "committing",
            Self::Merging => "merging",
        }
    }
}

/// 单次进度汇报：当前阶段、累计计数、可选总数，和最近碰到的文件路径。
#[derive(Debug, Clone)]
pub struct IndexProgress {
    /// 当前所处的构建阶段。
    pub stage: IndexStage,
    /// 当前阶段的累计计数：
    /// - `Scanning`：已发现的文件数；
    /// - `Indexing` / `Committing` / `Merging`：累计处理的文件数（收录 + 跳过）。
    pub processed: usize,
    /// 待处理文件总数；枚举完成进入 `Indexing` 后有确定值，`Scanning` 或
    /// 流式增量路径下为 `None`。
    pub total: Option<usize>,
    /// 最近发现或处理完的文件路径；提交/合并阶段为空路径。
    pub path: PathBuf,
}

/// `remove_dir_all` 撞上 `PermissionDenied` 时的重试次数上限（首次尝试之外
/// 还会再试这么多次）。
const REMOVE_DIR_ALL_RETRIES: u32 = 4;
/// 重试的起始等待时长，按 2 倍指数退避递增（50ms、100ms、200ms、400ms）。
const REMOVE_DIR_ALL_RETRY_BASE_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

fn is_transient_remove_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::DirectoryNotEmpty
    ) || err.raw_os_error() == Some(32)
}

/// 删整个目录，撞上 Windows 句柄延迟释放（`PermissionDenied`、`DirectoryNotEmpty`
/// / `ERROR_DIR_NOT_EMPTY`、`ERROR_SHARING_VIOLATION`）时按指数退避重试几次再放弃。
///
/// Windows 下删索引目录是 flaky 测试、生产 rebuild 与存储目录迁移共同的根因：tantivy 的
/// mmap/合并线程、notify 的目录句柄、OCR worker 释放句柄都不一定跟"调用方
/// 认为已经用完了"这个时间点同步——句柄晚释放几十毫秒很常见，文件进入
/// delete-pending 状态会让 `remove_dir_all` 报 `PermissionDenied` 或 `os error 145`
/// （目录不是空的）。标准库只试一次就会直接报错；这里给它一点时间让句柄自然
/// 释放，别的错误（目录本来就不存在等）照常直接透传，不掩盖真实故障。
pub fn remove_dir_all_retrying(path: &Path) -> std::io::Result<()> {
    let mut delay = REMOVE_DIR_ALL_RETRY_BASE_DELAY;
    for attempt in 1..=REMOVE_DIR_ALL_RETRIES {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(err) if attempt > 1 && err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) if is_transient_remove_error(&err) => {
                crate::diag::log_warn(
                    "indexer",
                    tr!(
                        "删除目录 {} 遇到句柄未释放（第 {attempt}/{REMOVE_DIR_ALL_RETRIES} 次重试前等待 {delay:?}）: {err}",
                        crate::display_path(&path.to_string_lossy())
                    ),
                );
                std::thread::sleep(delay);
                delay *= 2;
            }
            Err(err) => return Err(err),
        }
    }
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// 遍历 `root` 下所有该收录的文件路径，统一应用跳过规则（排除目录、隐藏目录、
/// `.gitignore` / `.dowseignore`）。全量重建、启动对账、监听时目录整体移入都共用
/// 这一处遍历逻辑，保证三条路径"哪些文件算数"的判断完全一致。排除目录列表与
/// ignore 开关取自进程级当前生效规则（见 `rules` 模块）。
pub(crate) fn walk_index_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    walk_index_files_with(root, crate::rules::active_rules())
}

/// [`walk_index_files`] 的纯函数版：排除判定接收显式规则，不碰进程级全局，
/// 便于单测。规则用 `Arc` 传进来直接 move 进 `filter_entry` 闭包，让它随迭代器
/// 存活整个遍历过程。
pub(crate) fn walk_index_files_with(
    root: &Path,
    rules: std::sync::Arc<crate::rules::IndexRules>,
) -> impl Iterator<Item = PathBuf> {
    walk_index_files_under_root(root, root, rules)
}

/// 从 `start_dir` 向下遍历文件，但以 `scope_root`（及其外层 `.git` 仓根）作为
/// `.gitignore` / `.dowseignore` 的作用域起点。供监听 `PendingOp::UpsertTree`
/// 展开子目录时复用顶层注册根的 ignore 上下文。
pub(crate) fn walk_index_files_under_root(
    start_dir: &Path,
    scope_root: &Path,
    rules: std::sync::Arc<crate::rules::IndexRules>,
) -> impl Iterator<Item = PathBuf> {
    let respect_gitignore = rules.respect_gitignore;
    walk_index_files_under_root_with_ignore(start_dir, scope_root, rules, respect_gitignore)
}

/// 同 [`walk_index_files_under_root`]，但允许由根目录策略显式覆写 `respect_gitignore`
/// （同时始终应用全局 `rules.ignore_patterns` 与 `.dowseignore`）。
pub(crate) fn walk_index_files_under_root_with_ignore(
    start_dir: &Path,
    scope_root: &Path,
    rules: std::sync::Arc<crate::rules::IndexRules>,
    respect_gitignore: bool,
) -> impl Iterator<Item = PathBuf> {
    crate::scan::scan(start_dir, scope_root, rules, respect_gitignore, Some).flatten()
}

/// 按卷能力探测选文件清单的产出方式：NTFS + 管理员权限就用 MFT 快速枚举，
/// 拿不到就退回 [`walk_index_files`]（设计文档第一节的降级判定），并按根目录独立策略
/// [`crate::meta::RootOptions`] 决定 `.gitignore` 开关（同时应用全局 `ignore_patterns` 与 `.dowseignore`）。
pub(crate) fn collect_index_files_with_options_and_progress(
    target_dir: &Path,
    index_dir: &Path,
    rules: std::sync::Arc<crate::rules::IndexRules>,
    root_opts: crate::meta::RootOptions,
    on_progress: &mut impl FnMut(IndexProgress),
) -> (Vec<PathBuf>, HashMap<VolumeKey, UsnCursor>) {
    let respect_gitignore = root_opts.effective_respect_gitignore(&rules);
    let storage_filter = crate::storage::StorageFilter::new(index_dir);
    let check_storage = storage_filter.overlaps_root(target_dir);
    on_progress(IndexProgress {
        stage: IndexStage::Scanning,
        processed: 0,
        total: None,
        path: target_dir.to_path_buf(),
    });
    if let RootCapability::Fast { volume } = volume::probe_root_capability(target_dir)
        && let Some((files, cursors)) =
            collect_via_mft(&volume, target_dir, &rules, respect_gitignore)
    {
        let files: Vec<PathBuf> = if check_storage {
            files
                .into_iter()
                .filter(|p| !storage_filter.is_artifact(p))
                .collect()
        } else {
            files
        };
        if !files.is_empty() {
            on_progress(IndexProgress {
                stage: IndexStage::Scanning,
                processed: files.len(),
                total: None,
                path: files.last().cloned().unwrap_or_default(),
            });
        }
        return (files, cursors);
    }
    let mut files = Vec::new();
    for path in
        walk_index_files_under_root_with_ignore(target_dir, target_dir, rules, respect_gitignore)
    {
        if check_storage && storage_filter.is_artifact(&path) {
            continue;
        }
        files.push(path);
        if files.len().is_multiple_of(SCAN_PROGRESS_INTERVAL) {
            on_progress(IndexProgress {
                stage: IndexStage::Scanning,
                processed: files.len(),
                total: None,
                path: files.last().cloned().unwrap_or_default(),
            });
        }
    }
    if !files.is_empty() && !files.len().is_multiple_of(SCAN_PROGRESS_INTERVAL) {
        on_progress(IndexProgress {
            stage: IndexStage::Scanning,
            processed: files.len(),
            total: None,
            path: files.last().cloned().unwrap_or_default(),
        });
    }
    // 多个线程扫出来的顺序每次不同；排好序，每次建出来的索引才一样。
    files.sort_unstable();
    (files, HashMap::new())
}

#[cfg(windows)]
fn collect_via_mft(
    volume: &VolumeKey,
    target_dir: &Path,
    rules: &crate::rules::IndexRules,
    respect_gitignore: bool,
) -> Option<(Vec<PathBuf>, HashMap<VolumeKey, UsnCursor>)> {
    // 先拍游标快照、再枚举——顺序很关键：枚举期间如果有并发改动写进了
    // USN Journal，只要它们的 usn >= 这个快照的 next_usn，后续补账/live
    // 监听就一定会重放到；反过来"枚举完再拍快照"会漏掉枚举过程中发生的变更。
    let cursor = match crate::usn::snapshot_journal(volume) {
        Ok(cursor) => cursor,
        Err(err) => {
            crate::diag::log_warn(
                "indexer",
                tr!("拍 USN 游标快照失败（{volume}），MFT 快速路径整体回退: {err:#}"),
            );
            return None;
        }
    };
    let (_table, files, stats) = match crate::mft::enumerate_with_skip_cloud(
        volume,
        std::slice::from_ref(&target_dir.to_path_buf()),
        rules.skip_cloud_placeholders,
    ) {
        Ok(result) => result,
        Err(err) => {
            crate::diag::log_warn(
                "indexer",
                tr!("MFT 快速枚举失败（{volume}），回退到目录遍历: {err:#}"),
            );
            return None;
        }
    };
    crate::diag::log_info(
        "indexer",
        tr!(
            "MFT 快速枚举（{volume}）：整卷扫到 {} 条记录，落在监听根内 {} 条",
            stats.scanned,
            stats.matched
        ),
    );
    // MFT 枚举本身不像 walkdir 那样能按目录下钻剪枝，只能拿到重建好的完整路径
    // 再逐条筛掉穿过排除目录以及命中全局忽略规则 / .gitignore / .dowseignore 的文件，
    // 让快车道跟 `walk_index_files` 的排除口径完全一致。
    let mut ignore = crate::ignore_rules::IgnoreMatcher::with_global_patterns(
        target_dir,
        respect_gitignore,
        &rules.ignore_patterns,
    );
    let files: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| !rules.path_under_excluded_dir(p, target_dir) && !ignore.is_ignored(p, false))
        .collect();
    let mut cursors = HashMap::new();
    cursors.insert(volume.clone(), cursor);
    Some((files, cursors))
}

#[cfg(not(windows))]
fn collect_via_mft(
    _volume: &VolumeKey,
    _target_dir: &Path,
    _rules: &crate::rules::IndexRules,
    _respect_gitignore: bool,
) -> Option<(Vec<PathBuf>, HashMap<VolumeKey, UsnCursor>)> {
    None
}

/// 读文件的 (mtime 毫秒, size 字节)，喂给 schema 的 mtime/size 字段和启动对账。
/// 取毫秒而不是秒：同一秒内内容变了但字节数没变的编辑，秒级 mtime 会漏掉。
/// 拿不到元数据（文件刚被删等）返回 None，调用方自己决定当 (0,0) 还是跳过。
pub(crate) fn file_stat(path: &Path) -> Option<(i64, u64)> {
    if let Some(stat) = crate::cloud::quick_file_stat(path) {
        return Some(stat);
    }
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

/// 抽取一个文件并写进索引（不 commit）。返回 [`AddOutcome`]：收录 / 跳过 /
/// 因体积超限跳过。全量重建和增量更新共用这一处建文档逻辑，保证两条路径写进去
/// 的字段完全一致。
///
/// `index_dir` 只有图片分支会用到（去查/写 OCR 队列的持久化状态），文本文件的
/// 建文档逻辑跟里程碑 3 完全一样。
#[cfg(test)]
pub(crate) fn add_file_document_with(
    writer: &IndexWriter,
    fields: &Fields,
    path: &Path,
    index_dir: &Path,
    rules: &crate::rules::IndexRules,
) -> Result<AddOutcome> {
    if crate::storage::is_storage_artifact(path, index_dir) {
        return Ok(AddOutcome::Skipped);
    }
    read_file(path, index_dir, rules, Default::default()).write(writer, fields, path, index_dir)
}

/// `kind` 字段的第二个值，标记读过里面文字的视频和音频。对账靠它找出开关变了之后要重读的文件，
/// 不用去解压正文。
pub(crate) const MEDIA_TEXT_READ: &str = "media-text";

/// 建文档前从磁盘上读出来的东西。
pub(crate) enum FileRead {
    Skip(AddOutcome),
    Document {
        mtime: i64,
        size: u64,
        kind: &'static str,
        content: String,
        /// 读过视频里的字幕或 MP3 的标签（不管有没有），见 [`MEDIA_TEXT_READ`]。
        media_text_read: bool,
    },
    /// 图片或扫描件，文字要靠 OCR。
    NeedsOcr {
        mtime: i64,
        size: u64,
    },
}

impl FileRead {
    /// 写进索引（不 commit），需要 OCR 的顺便排队。
    pub(crate) fn write(
        self,
        writer: &IndexWriter,
        fields: &Fields,
        path: &Path,
        index_dir: &Path,
    ) -> Result<AddOutcome> {
        match self {
            Self::Skip(outcome) => Ok(outcome),
            // 图片：内容来自 OCR，可能是缓存命中的旧识别结果（全量重建索引时最常见），
            // 也可能是刚发现、还没识别完的占位符（content 为空字符串，文件名先可搜，正文等
            // 后台 worker 池处理完再回填）。
            Self::NeedsOcr { mtime, size } => {
                let queue = OcrQueue::for_index_dir(index_dir);
                let content = queue.cached_content(path, mtime, size).unwrap_or_else(|| {
                    queue.enqueue(path.to_path_buf(), mtime, size);
                    String::new()
                });
                add_ocr_document_with_content(writer, fields, path, mtime, size, &content)?;
                Ok(AddOutcome::Indexed)
            }
            Self::Document {
                mtime,
                size,
                kind,
                content,
                media_text_read,
            } => {
                if ocr::is_pdf(path) {
                    // 若该路径此前曾作为无文本扫描件排进 OCR 队列、后被覆盖为带原生文本层的 PDF，清掉陈旧待处理项。
                    OcrQueue::for_index_dir(index_dir).cancel_pending(path);
                }
                let mut document = file_document(fields, path, mtime, size, kind, &content);
                if media_text_read {
                    document.add_text(fields.kind, MEDIA_TEXT_READ);
                }
                writer.add_document(document)?;
                Ok(AddOutcome::Indexed)
            }
        }
    }
}

/// 读一个文件，不碰索引和 OCR 队列，所以可以在任意线程上跑。按根目录的策略
/// 控制是否收录图片及无原生文本层的扫描件 PDF（带原生文本层的 PDF 照常抽取索引）。
///
/// 假设调用方已通过 [`crate::storage::StorageFilter`] 排除当前索引自身的存储产物，避免在
/// 数万文件的批量重建/补扫循环中重复执行 `canonicalize()`。
pub(crate) fn read_file(
    path: &Path,
    index_dir: &Path,
    rules: &crate::rules::IndexRules,
    opts: crate::meta::RootOptions,
) -> FileRead {
    let ocr_enabled = opts.effective_ocr_enabled();
    let skip = FileRead::Skip(AddOutcome::Skipped);
    if crate::secret_guard::is_sensitive_path(path) || crate::cloud::is_symlink_path(path) {
        return skip;
    }
    if crate::cloud::should_skip_path(path, rules) {
        return skip;
    }
    if rules.is_path_ext_excluded(path) {
        return skip;
    }
    if let Ok(canon) = path.canonicalize()
        && (crate::secret_guard::is_sensitive_path(&canon)
            || crate::storage::is_storage_artifact(&canon, index_dir))
    {
        return skip;
    }
    if ocr::is_image(path) {
        if !ocr_enabled {
            return skip;
        }
        // 图片走 OCR，体积上限是另一套（ocr::MAX_IMAGE_BYTES），超限按普通跳过
        // 计，不并进文本抽取的"因体积超限跳过"统计。
        return read_image(path);
    }

    if let Some(kind) = media_kind(path, rules) {
        // 最多读出里面的字幕或标签，不整个读进来，所以不受体积上限约束。
        let Some((mtime, size)) = file_stat(path).filter(|(_, size)| *size > 0) else {
            return skip;
        };
        let text = crate::media::wants_text(path, opts)
            .then(|| crate::media::read_text(path))
            .flatten();
        let mut content = parent_dirs_text(path);
        if let Some(text) = text.as_deref().filter(|text| !text.is_empty()) {
            content.push('\n');
            content.push_str(text);
        }
        return FileRead::Document {
            mtime,
            size,
            kind,
            content,
            media_text_read: text.is_some(),
        };
    }

    let Some(content) = extract_text_with(path, rules) else {
        // 抽不出文本可能只是不支持的格式/损坏，也可能是本应可抽取但体积超限。
        // 只对"本应可抽取的类型"再查一次体积，把超限跳过跟其它跳过区分开——
        // 普通不可抽取类型（.exe 等）不做这次多余的 stat。
        if is_extractable_with(path, rules)
            && let Some((_, size)) = file_stat(path)
            && size > crate::extract::max_bytes_for_path(path, rules)
        {
            return FileRead::Skip(AddOutcome::SkippedOversize);
        }
        // 体积未超限但抽不出文本层的 PDF（常见于纯图片扫描件），在启用 OCR 时回落到系统离线 OCR 队列：
        // 先写 `kind = "text"` / `ext = "pdf"` 占位文档保证文件名即刻可搜，正文由后台 OCR 回填。
        if ocr::is_pdf(path) && ocr_enabled {
            return read_scanned_pdf(path, rules);
        }
        return skip;
    };
    let (mtime, size) = file_stat(path).unwrap_or((0, 0));
    FileRead::Document {
        mtime,
        size,
        kind: "text",
        content,
        media_text_read: false,
    }
}

/// 单文件超过 OCR 体积上限时整篇跳过（不占位、不入 OCR 队列），跟文本文件超限
/// 时 `extract_text` 返回 None 被跳过是同一语义。
fn read_image(path: &Path) -> FileRead {
    match file_stat(path) {
        Some((mtime, size)) if size <= ocr::MAX_IMAGE_BYTES => FileRead::NeedsOcr { mtime, size },
        _ => FileRead::Skip(AddOutcome::Skipped),
    }
}

/// 扫描件 PDF：无原生文本层时走与图片同款的 OCR 缓存查询 + 占位入队逻辑，
/// 但索引里的 `fields.kind` 保持 `"text"`、`fields.ext` 为 `"pdf"`，确保 `ext:pdf`
/// 和文档类（`doc`）筛选器照常命中它。
fn read_scanned_pdf(path: &Path, rules: &crate::rules::IndexRules) -> FileRead {
    match file_stat(path) {
        Some((mtime, size)) if size > 0 => {
            if size > rules.max_file_bytes() {
                FileRead::Skip(AddOutcome::SkippedOversize)
            } else {
                FileRead::NeedsOcr { mtime, size }
            }
        }
        _ => FileRead::Skip(AddOutcome::Skipped),
    }
}

/// 扫描件 `.pdf` 记作 `"text"`（保持文档属性一致），其余图片扩展名记作 `"image"`。
fn ocr_kind(path: &Path) -> &'static str {
    if ocr::is_pdf(path) { "text" } else { "image" }
}

/// 多线程读一批 `(文件, 所在根目录的策略)`，按顺序返回结果。
pub(crate) fn read_files(
    files: Vec<(PathBuf, crate::meta::RootOptions)>,
    index_dir: &Path,
    rules: &std::sync::Arc<crate::rules::IndexRules>,
    threads: usize,
) -> impl Iterator<Item = Result<(PathBuf, Option<FileRead>), crate::read_ahead::Stopped>> + use<> {
    let index_dir = index_dir.to_path_buf();
    let (cost_rules, rules) = (rules.clone(), rules.clone());
    crate::read_ahead::ReadAhead::new(
        files
            .into_iter()
            .map(|(path, opts)| (path.clone(), Some((path, opts)))),
        threads,
        None,
        move |(path, opts): &(PathBuf, crate::meta::RootOptions)| {
            crate::read_ahead::memory_cost(path, &cost_rules, *opts)
        },
        move || {
            let (index_dir, rules) = (index_dir.clone(), rules.clone());
            move |(path, opts): (PathBuf, crate::meta::RootOptions)| {
                read_file(&path, &index_dir, &rules, opts)
            }
        },
    )
}

/// 用已知内容（OCR worker 识别完的最终结果，或者上面缓存命中的旧结果）直接建一篇
/// OCR 产出文档，不碰 OCR 队列——OcrPipeline 的 worker 写回结果时也是调这个。
///
/// 扫描件 `.pdf` 写 `fields.kind => "text"`（保持文档属性一致），其余图片扩展名写 `"image"`。
pub(crate) fn add_ocr_document_with_content(
    writer: &IndexWriter,
    fields: &Fields,
    path: &Path,
    mtime: i64,
    size: u64,
    content: &str,
) -> Result<()> {
    add_document_with_kind(writer, fields, path, mtime, size, ocr_kind(path), content)
}

/// 写一篇文档，除正文和 `kind` 外的字段都从路径推出。
#[allow(clippy::too_many_arguments)]
fn add_document_with_kind(
    writer: &IndexWriter,
    fields: &Fields,
    path: &Path,
    mtime: i64,
    size: u64,
    kind: &str,
    content: &str,
) -> Result<()> {
    let file = file_document(fields, path, mtime, size, kind, content);
    writer.add_document(file)?;
    Ok(())
}

fn file_document(
    fields: &Fields,
    path: &Path,
    mtime: i64,
    size: u64,
    kind: &str,
    content: &str,
) -> TantivyDocument {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    // path_text：path 的分词镜像，值同 path，只是走 jieba 分词、不落 STORED，专供 `path:` 查询。
    let path_str = path.to_string_lossy().into_owned();
    doc!(
        fields.path => path_str.clone(),
        fields.name => name.clone(),
        fields.ext => ext,
        fields.kind => kind,
        fields.content => content.to_string(),
        fields.mtime => mtime,
        fields.size => size,
        fields.path_text => path_str,
        fields.name_chars => name.clone(),
        fields.content_chars => content.to_string(),
        fields.name_prefixes => name,
        fields.content_prefixes => content.to_string(),
    )
}

/// 把已收录的 `stored` 换成新路径，其余原样，不读磁盘上的文件。
pub(crate) fn relocated_document(
    fields: &Fields,
    stored: &TantivyDocument,
    path: &Path,
) -> TantivyDocument {
    let text = |field| {
        stored
            .get_first(field)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
    };
    let mtime = stored.get_first(fields.mtime).and_then(|v| v.as_i64());
    let size = stored.get_first(fields.size).and_then(|v| v.as_u64());
    let mut document = file_document(
        fields,
        path,
        mtime.unwrap_or_default(),
        size.unwrap_or_default(),
        text(fields.kind),
        text(fields.content),
    );
    for extra in stored.get_all(fields.kind).skip(1) {
        document.add_text(fields.kind, extra.as_str().unwrap_or_default());
    }
    document
}

/// 索引提交尾部的顺序不变量：**先**把 OCR 队列状态落盘，**后**提交 tantivy 的
/// 索引写入。全量重建（本文件）和增量更新批处理尾部（`updater.rs::apply`）
/// 都通过这一个函数收尾，顺序只需要在这一处锁死——两个调用方各自决定"要不要
/// 存 OCR 队列"（`save_ocr_queue` 传空操作即可跳过），但只要传了非空操作，
/// 它必须先于 `commit_writer` 执行完。
///
/// 为什么方向不能反：图片文档一入索引就带着正确的 (mtime,size)（哪怕内容还是
/// 占位的空字符串），如果先 commit 再存队列，进程恰好在两步之间崩溃时，索引
/// 里已经落地的占位文档会让下次启动对账判定"这张图片没有变化"，而队列里记着
/// 的"这张图片还没识别"却没能持久化——这张图片的文字就永远进不了索引。反过来，
/// 队列先落盘、索引后提交：崩溃后最坏情况是重复识别一张已经处理过的 pending
/// 图片，幂等无害。
pub(crate) fn commit_index_tail(
    save_ocr_queue: impl FnOnce() -> Result<()>,
    commit_writer: impl FnOnce() -> Result<()>,
) -> Result<()> {
    save_ocr_queue()?;
    commit_writer()
}

/// v0 策略：全量重建。删掉旧索引目录，从头扫一遍。
/// 增量更新是里程碑 3 的事，现在先把"能搜"跑通。
///
/// 不需要进度直播的调用方（测试、内部各处对账/重建路径）走这个薄封装，
/// 回调是空操作——真正的实现和进度上报都在 `rebuild_index_with_progress`。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::Path;
/// use dowse::rebuild_index;
///
/// let stats = rebuild_index(Path::new("./my-index"), Path::new("./my-documents"))?;
/// println!(
///     "收录 {} 个文件，跳过 {}，耗时 {:.1}s",
///     stats.indexed, stats.skipped, stats.seconds
/// );
/// # Ok(())
/// # }
/// ```
pub fn rebuild_index(index_dir: &Path, target_dir: &Path) -> Result<IndexStats> {
    rebuild_index_with_progress(index_dir, target_dir, |_| {})
}

/// 全量重建撞上 Windows 上实时扫描的杀毒/EDR 软件时，tantivy 的索引写入
/// 线程会在新建段文件的一瞬间被拒绝访问（`ERROR_ACCESS_DENIED`），进而把
/// 整个 `IndexWriter` 判定为"已死"，往外抛的是笼统的 "index writer was
/// killed"，看不到具体是哪个文件、什么原因——排障时强制在这条路径上追加
/// `commit()` 才挖出真实的底层错误是某个刚建的段文件 `OpenWriteError`/
/// `PermissionDenied`（Windows 错误码 5）。这跟 `remove_dir_all_retrying`
/// 处理的"目录没删干净"是两回事：这里索引目录是全新建的，问题出在扫描器
/// 和 tantivy 高频建/删文件之间的瞬时竞争，属于外部软件的一次性抖动。
///
/// 全量重建本来就是从头删/建索引目录，天然幂等——整次重试比在 tantivy
/// 内部找钩子补丁更可靠。仅在命中这个特征错误时重试，别的错误（磁盘满、
/// 目标目录不存在等）照常直接透传。
const REBUILD_RETRIES: u32 = 10;
/// 重试之间给扫描器一点喘息时间再动手，太快重试等于原地反复撞同一堵墙；
/// 按 2 倍指数退避递增（300ms、600ms……），跟 `remove_dir_all_retrying`
/// 同一套思路，封顶避免最坏情况下退避本身拖太久。
const REBUILD_RETRY_BASE_DELAY: std::time::Duration = std::time::Duration::from_millis(300);
const REBUILD_RETRY_MAX_DELAY: std::time::Duration = std::time::Duration::from_secs(3);

/// 每次尝试用几个 tantivy 写入线程：并发建/删文件的规模越大，越容易撞上
/// 扫描器（见 `rebuild_index_attempt` 里的解释）。第一次尝试按常规折中的
/// 4 线程跑（吞吐还过得去），连续失败就说明这台机器眼下的扫描器压力偏大，
/// 后面几次重试逐步收窄并发规模，用吞吐换成功率——第 8 次起降到只剩 1
/// 线程，跟单线程写入等价，实测这是最不容易再撞上的配置。
fn writer_threads_for_attempt(attempt: u32) -> usize {
    match attempt {
        1..=4 => 4,
        5..=7 => 2,
        _ => 1,
    }
}

/// 判定一次重建失败是不是上面说的"被扫描器打断的瞬时竞争"。这个根因在
/// tantivy 里会以两种不同的外壳冒出来，两种都要认：
///
/// - 建文档循环里调用 `add_document` 时撞上：某个 worker 线程早先已经
///   因为这个原因死了，写入端被判定"已死"，这时候拿到的是笼统的
///   `TantivyError::ErrorInThread`，看不到具体是哪个文件、什么原因
///   （tantivy 自己也没往外传）。
/// - 一路挺到 `commit()` 才撞上：这时候 tantivy 会把真正死掉的那个
///   worker 线程的原始错误直接吐出来，是 `TantivyError::OpenWriteError`
///   包着 Windows 错误码 5（`PermissionDenied`）——排障记录里就是靠这条
///   路径才挖到真实根因。只在两种外壳下都遇到过，所以只认这两种，别的
///   IoError（比如磁盘满、路径不存在）不在这个判据里，照常直接透传。
pub(crate) fn is_transient_writer_killed(err: &anyhow::Error) -> bool {
    err.chain().any(
        |cause| match cause.downcast_ref::<tantivy::TantivyError>() {
            Some(tantivy::TantivyError::ErrorInThread(_)) => true,
            Some(tantivy::TantivyError::OpenWriteError(
                tantivy::directory::error::OpenWriteError::IoError { io_error, .. },
            )) => io_error.kind() == std::io::ErrorKind::PermissionDenied,
            Some(tantivy::TantivyError::OpenWriteError(
                tantivy::directory::error::OpenWriteError::FileAlreadyExists(_),
            )) => true,
            Some(tantivy::TantivyError::IoError(io_error)) => {
                io_error.kind() == std::io::ErrorKind::PermissionDenied
            }
            _ => false,
        },
    )
}

/// 确定性故障注入点（仅单测使用，验证全量重建在任意阶段中断都不会破坏现役索引）。
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RebuildFault {
    BeforeCommit,
    AfterCommitBeforeValidate,
    AfterValidateBeforeActivate,
    BeforeActivateMeta,
}

/// 暂存代际目录的 RAII 清理守卫：只要未在激活成功后显式 `disarm()`，无论是构建错误、
/// 激活错误还是栈展开 unwind，都会自动删除半成品暂存代际目录。
struct StagingDirGuard {
    dir: PathBuf,
    armed: bool,
}

impl StagingDirGuard {
    fn new(dir: PathBuf) -> Self {
        Self { dir, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        if self.armed && self.dir.exists() {
            let _ = remove_dir_all_retrying(&self.dir);
        }
    }
}

#[cfg(test)]
fn check_fault(fault: Option<RebuildFault>, point: RebuildFault) -> Result<()> {
    if fault == Some(point) {
        bail!("injected rebuild fault at {point:?}");
    }
    Ok(())
}

/// 激活前校验暂存代际目录：以独立只读句柄打开并核对文档总数，确保不会把半成品或
/// 损坏段切为现役索引（Issue #52）。
fn validate_staging_generation(staging_dir: &Path, expected_docs: usize) -> Result<()> {
    let index = Index::open_in_dir(staging_dir)
        .with_context(|| tr!("暂存索引代际校验打开失败: {}", staging_dir.display()))?;
    register_tokenizers(&index);
    let reader = index
        .reader()
        .context(crate::i18n::tr_str("暂存索引代际创建只读 reader 失败"))?;
    let actual = reader.searcher().num_docs();
    if actual != expected_docs as u64 {
        bail!(tr!(
            "暂存索引代际文档数校验不一致（期望 {}，实际 {}）",
            expected_docs,
            actual
        ));
    }
    Ok(())
}

/// 同 `rebuild_index`，多一个进度回调：按阶段（Scanning / Indexing / Committing / Merging）
/// 实时上报进度。CLI 的 `dowse index` 和浮窗的"建索引"都走这个，一份实现两处消费。
///
/// 崩溃安全保证（Issue #52）：每次重建都在新的暂存代际目录
/// `<index_dir>/generations/<gen_id>` 内构建、提交、合并并只读校验，全部通过后
/// 才先把 OCR 队列落盘、再原子替换 `index-meta.json` 指向新代际。任意步骤失败或
/// 进程崩溃时，现役旧索引保持完好可读。
pub fn rebuild_index_with_progress(
    index_dir: &Path,
    target_dir: &Path,
    on_progress: impl FnMut(IndexProgress),
) -> Result<IndexStats> {
    rebuild_index_with_options_and_progress(
        index_dir,
        target_dir,
        crate::meta::RootOptions::default(),
        on_progress,
    )
}

/// 同 [`rebuild_index_with_progress`]，可为初始根目录指定独立的 [`crate::RootOptions`]
/// （`.gitignore` 与离线 OCR 开关），并持久化写入 `meta.json`。
pub fn rebuild_index_with_options_and_progress(
    index_dir: &Path,
    target_dir: &Path,
    root_opts: crate::meta::RootOptions,
    on_progress: impl FnMut(IndexProgress),
) -> Result<IndexStats> {
    rebuild_index_inner(
        index_dir,
        target_dir,
        root_opts,
        on_progress,
        #[cfg(test)]
        None,
    )
}

/// [`rebuild_all_roots_with_progress`] 的结果。
#[derive(Debug, Clone)]
pub struct RebuildAllStats {
    /// 全部在线根合计的收录/跳过统计。
    pub stats: IndexStats,
    /// 本次重建收录的在线根。
    pub rebuilt_roots: Vec<PathBuf>,
    /// 当前离线（如外接盘未插）的根：未收录文档，但注册与独立策略原样保留。
    pub offline_roots: Vec<PathBuf>,
}

/// 一个待重建的根及其策略；离线根只登记、不扫描。
struct RootPlan {
    path: PathBuf,
    opts: crate::meta::RootOptions,
    online: bool,
    /// 所在卷的标识；离线根沿用之前记下的。
    volume: Option<String>,
}

/// 从零重建**全部**已注册根，用于 schema 升级或代际损坏后的恢复。
///
/// 所有在线根写进同一个暂存代际，再连同完整根列表与各根 [`crate::RootOptions`] 一次性原子
/// 激活：中途退出或失败时旧 `meta.json` 原样保留，下次仍能恢复全部目录。离线根保留注册，
/// 重新上线后由启动对账补齐。
///
/// `extra` 可顺带加入一个新根（或覆盖某个已有根的策略；策略传 `None` 则沿用已有配置）。
///
/// # Errors
///
/// 没有任何已注册根、所有根均离线、`extra` 与已有根嵌套，或重建本身失败时返回 `Err`。
pub fn rebuild_all_roots_with_progress(
    index_dir: &Path,
    extra: Option<(&Path, Option<crate::meta::RootOptions>)>,
    on_progress: impl FnMut(IndexProgress),
) -> Result<RebuildAllStats> {
    // 持锁后再读根列表，避免与另一进程的加根/移除根交错。
    let _writer_lock = crate::meta::acquire_writer_lock(index_dir)?;
    let mut roots = crate::meta::recoverable_roots_with_options(index_dir)?;
    // 盘符变了的根按新路径重建。
    let known: Vec<_> = roots
        .iter()
        .map(|root| (root.path.clone(), root.volume.clone()))
        .collect();
    let moves = crate::drives::find_moves(&known, None);
    for root in &mut roots {
        if let Some(moved) = moves.iter().find(|m| m.from == root.path) {
            root.path = moved.to.clone();
        }
    }
    if let Some((path, opts)) = extra {
        let path = path
            .canonicalize()
            .with_context(|| tr!("目录不存在: {}", path.display()))?;
        if let Some(existing) = roots
            .iter_mut()
            .find(|root| crate::meta::same_root_path(&root.path, &path))
        {
            crate::drives::ensure_same_drive(index_dir, &path)?;
            existing.opts = opts.unwrap_or(existing.opts);
        } else {
            let registered: Vec<PathBuf> = roots.iter().map(|root| root.path.clone()).collect();
            crate::meta::assert_no_root_nesting(&registered, &path)?;
            roots.push(crate::meta::RecoverableRoot {
                path,
                opts: opts.unwrap_or_default(),
                volume: None,
            });
        }
    }
    if roots.is_empty() {
        bail!(crate::i18n::tr_str("当前没有已注册的索引目录"));
    }

    let plans: Vec<RootPlan> = roots
        .into_iter()
        .map(|root| {
            let online = root.path.is_dir()
                && crate::volume::volume_presence(&root.path, root.volume.as_deref())
                    == crate::volume::VolumePresence::Here;
            if online {
                let path = root.path.canonicalize().unwrap_or(root.path);
                RootPlan {
                    volume: crate::volume::volume_id(&path),
                    path,
                    opts: root.opts,
                    online,
                }
            } else {
                RootPlan {
                    path: root.path,
                    opts: root.opts,
                    online,
                    volume: root.volume,
                }
            }
        })
        .collect();
    if !plans.iter().any(|plan| plan.online) {
        bail!(crate::i18n::tr_str(
            "已注册的索引目录当前均离线或不存在，无法重建索引"
        ));
    }

    // 只改内存：激活新代际时才落盘，中途失败会丢弃。
    OcrQueue::for_index_dir(index_dir).move_roots(&moves);
    let stats = rebuild_plans_locked(
        index_dir,
        &plans,
        on_progress,
        #[cfg(test)]
        None,
    )?;
    let (online, offline): (Vec<_>, Vec<_>) = plans.into_iter().partition(|plan| plan.online);
    let paths = |plans: Vec<RootPlan>| plans.into_iter().map(|plan| plan.path).collect();
    Ok(RebuildAllStats {
        stats,
        rebuilt_roots: paths(online),
        offline_roots: paths(offline),
    })
}

fn rebuild_index_inner(
    index_dir: &Path,
    target_dir: &Path,
    root_opts: crate::meta::RootOptions,
    on_progress: impl FnMut(IndexProgress),
    #[cfg(test)] fault: Option<RebuildFault>,
) -> Result<IndexStats> {
    // 入口统一尝试 canonicalize 目标根目录，使公开 API `rebuild_index` 与 `add_root`/`watch` 路径形态完全一致。
    let canonical_target = target_dir
        .canonicalize()
        .unwrap_or_else(|_| target_dir.to_path_buf());
    let plan = RootPlan {
        volume: crate::volume::volume_id(&canonical_target),
        path: canonical_target,
        opts: root_opts,
        online: true,
    };

    // 获取跨进程索引排他写入锁：若常驻托盘监听或另一 CLI 正在写入该索引，立即拒绝并返回 LockBusy。
    let _writer_lock = crate::meta::acquire_writer_lock(index_dir)?;
    rebuild_plans_locked(
        index_dir,
        std::slice::from_ref(&plan),
        on_progress,
        #[cfg(test)]
        fault,
    )
}

/// 代际重建主体；调用方必须已持有索引写入锁。
fn rebuild_plans_locked(
    index_dir: &Path,
    plans: &[RootPlan],
    mut on_progress: impl FnMut(IndexProgress),
    #[cfg(test)] fault: Option<RebuildFault>,
) -> Result<IndexStats> {
    // 开工前先清扫上次异常中断可能残留的无效暂存代际（不动当前激活代际）。
    let _ = cleanup_stale_generations(index_dir);

    // 开工前把这个索引目录旁的规则加载为进程级当前生效规则：底层的
    // walk_index_files/is_extractable/extract_text 都读全局，加载一次让本次
    // 重建整体尊重 rules.json（无规则文件时加载到的就是默认值，行为不变）。
    let rules = std::sync::Arc::new(crate::rules::load_active_rules(index_dir));

    let start = Instant::now();
    let mut delay = REBUILD_RETRY_BASE_DELAY;

    for attempt in 1..=REBUILD_RETRIES {
        let writer_threads = writer_threads_for_attempt(attempt);
        let gen_id = next_generation_id();
        let staging_dir = generation_dir(index_dir, &gen_id);
        let mut staging_guard = StagingDirGuard::new(staging_dir.clone());
        match rebuild_index_attempt(
            index_dir,
            &staging_dir,
            plans,
            writer_threads,
            &rules,
            &mut on_progress,
            #[cfg(test)]
            fault,
        ) {
            Ok((indexed, skipped, skipped_oversize, usn_cursors)) => {
                let activation = finish_rebuild(
                    index_dir,
                    &staging_dir,
                    &gen_id,
                    plans,
                    indexed,
                    skipped,
                    skipped_oversize,
                    usn_cursors,
                    start,
                    #[cfg(test)]
                    fault,
                );
                match activation {
                    Ok(stats) => {
                        staging_guard.disarm();
                        return Ok(stats);
                    }
                    Err(err) => {
                        drop(staging_guard);
                        OcrQueue::evict(index_dir);
                        return Err(err);
                    }
                }
            }
            Err(err) if attempt < REBUILD_RETRIES && is_transient_writer_killed(&err) => {
                drop(staging_guard);
                OcrQueue::evict(index_dir);
                crate::diag::log_warn(
                    "indexer",
                    tr!(
                        "全量重建撞上瞬时的索引写入中断（第 {attempt}/{REBUILD_RETRIES} 次，常见于杀毒/EDR 软件实时扫描新建文件），等待 {delay:?} 后在新暂存代际重试（现役索引未受影响）: {err:#}"
                    ),
                );
                std::thread::sleep(delay);
                delay = (delay * 2).min(REBUILD_RETRY_MAX_DELAY);
                continue;
            }
            Err(err) => {
                drop(staging_guard);
                OcrQueue::evict(index_dir);
                return Err(err);
            }
        }
    }
    unreachable!("循环要么在 Ok 分支返回，要么在最后一次尝试的 Err 分支返回")
}

/// 一次代际重建尝试：在全新 `staging_dir` 中建索引、提交、合并并只读校验，**不碰**
/// 现役索引目录与 `meta.json` / 落盘 OCR 队列。返回收录/跳过计数和 USN 游标基线，
/// 交给 `finish_rebuild` 做原子激活。
#[allow(clippy::too_many_arguments)]
fn rebuild_index_attempt(
    index_dir: &Path,
    staging_dir: &Path,
    plans: &[RootPlan],
    writer_threads: usize,
    rules: &std::sync::Arc<crate::rules::IndexRules>,
    on_progress: &mut impl FnMut(IndexProgress),
    #[cfg(test)] fault: Option<RebuildFault>,
) -> Result<(usize, usize, usize, HashMap<VolumeKey, UsnCursor>)> {
    if staging_dir.exists() {
        remove_dir_all_retrying(staging_dir)
            .context(crate::i18n::tr_str("清理暂存索引目录失败"))?;
    }
    std::fs::create_dir_all(staging_dir)
        .with_context(|| tr!("创建暂存索引目录失败: {}", staging_dir.display()))?;

    let (schema, fields) = build_schema();
    let index = Index::create_in_dir(staging_dir, schema)
        .with_context(|| tr!("初始化暂存索引失败: {}", staging_dir.display()))?;
    register_tokenizers(&index);

    // 200MB 的写入缓冲：攒满一批才刷盘，比逐篇写快一个量级。
    // `writer_threads` 由上层的 `writer_threads_for_attempt` 按重试次数递减传进来，
    // 第一次尝试给 4（吞吐折中），连续撞上杀软实时扫描就逐步收窄到 1。
    let mut writer: IndexWriter =
        index.writer_with_num_threads(writer_threads, 200 * 1024 * 1024)?;

    let mut indexed = 0usize;
    let mut skipped = 0usize;
    let mut skipped_oversize = 0usize;

    // 按卷判定走 MFT 快速枚举还是现有的 walkdir 遍历（设计文档第一节）。
    // 快速路径会在枚举前拍下 USN 游标基线，保证重建期间发生的并发文件变更在激活后
    // 能由 USN 回放补齐；慢速路径则由后续 `reconcile` 兜底补齐。
    let mut files: Vec<(PathBuf, crate::meta::RootOptions)> = Vec::new();
    let mut usn_cursors: HashMap<VolumeKey, UsnCursor> = HashMap::new();
    for plan in plans.iter().filter(|plan| plan.online) {
        let (root_files, root_cursors) = collect_index_files_with_options_and_progress(
            &plan.path,
            index_dir,
            rules.clone(),
            plan.opts,
            on_progress,
        );
        files.extend(root_files.into_iter().map(|file| (file, plan.opts)));
        // 同卷多根保留最早的基线，后续根扫描期间的变更才不会被回放漏掉。
        for (volume, cursor) in root_cursors {
            usn_cursors.entry(volume).or_insert(cursor);
        }
    }
    let total = files.len();

    on_progress(IndexProgress {
        stage: IndexStage::Indexing,
        processed: 0,
        total: Some(total),
        path: files
            .first()
            .map(|(path, _)| path.clone())
            .unwrap_or_default(),
    });

    let threads = crate::read_ahead::thread_count(
        rules,
        plans.iter().filter(|p| p.online).map(|p| p.path.as_path()),
    );
    for read in read_files(files, index_dir, rules, threads) {
        let (path, read) = read.expect("没有停止信号就不会中断");
        match read
            .expect("每个文件都要读")
            .write(&writer, &fields, &path, index_dir)?
        {
            AddOutcome::Indexed => indexed += 1,
            // 超限跳过既计入总跳过数，也单独累加一份明细。
            AddOutcome::Skipped => skipped += 1,
            AddOutcome::SkippedOversize => {
                skipped += 1;
                skipped_oversize += 1;
            }
        }
        let processed = indexed + skipped;
        if processed.is_multiple_of(PROGRESS_INTERVAL) || processed == total {
            on_progress(IndexProgress {
                stage: IndexStage::Indexing,
                processed,
                total: Some(total),
                path: path.clone(),
            });
        }
    }

    #[cfg(test)]
    check_fault(fault, RebuildFault::BeforeCommit)?;

    on_progress(IndexProgress {
        stage: IndexStage::Committing,
        processed: total,
        total: Some(total),
        path: PathBuf::new(),
    });

    writer
        .commit()
        .context(crate::i18n::tr_str("索引提交失败"))?;

    on_progress(IndexProgress {
        stage: IndexStage::Merging,
        processed: total,
        total: Some(total),
        path: PathBuf::new(),
    });

    // 合流线程的句柄要在这里 join 掉：commit 只是把变更写进段文件，后台
    // 合并线程可能还在跑，不等它们退出，段文件的 mmap 句柄不会释放。
    writer
        .wait_merging_threads()
        .context(crate::i18n::tr_str("等待索引合并线程退出失败"))?;

    #[cfg(test)]
    check_fault(fault, RebuildFault::AfterCommitBeforeValidate)?;

    // 激活前必须先在暂存目录做一次真实只读打开 + 文档数校验。
    validate_staging_generation(staging_dir, indexed)?;

    Ok((indexed, skipped, skipped_oversize, usn_cursors))
}

/// 代际重建校验通过后的原子激活收尾：
/// 1. 遵循耐久性顺序不变量（[`commit_index_tail`]）：先裁剪并落盘 OCR 队列，再原子
///    替换 `meta.json` 指向新代际 `gen_id`；
/// 2. 激活成功后尽力清扫已被淘汰的旧代际与历史平铺文件（若旧读句柄尚未释放，留待
///    `SearchState::replace` 后或下次启动自动清扫）。
#[allow(clippy::too_many_arguments)]
fn finish_rebuild(
    index_dir: &Path,
    staging_dir: &Path,
    gen_id: &str,
    plans: &[RootPlan],
    indexed: usize,
    skipped: usize,
    skipped_oversize: usize,
    usn_cursors: HashMap<VolumeKey, UsnCursor>,
    start: Instant,
    #[cfg(test)] fault: Option<RebuildFault>,
) -> Result<IndexStats> {
    #[cfg(test)]
    check_fault(fault, RebuildFault::AfterValidateBeforeActivate)?;

    let ocr_queue = OcrQueue::for_index_dir(index_dir);
    let roots: Vec<PathBuf> = plans.iter().map(|plan| plan.path.clone()).collect();
    let mut meta = IndexMeta {
        schema_version: SCHEMA_VERSION,
        roots: roots.clone(),
        usn_cursors,
        active_generation: Some(gen_id.to_string()),
        root_options: HashMap::new(),
        resync_roots: Vec::new(),
        root_volumes: HashMap::new(),
    };
    for plan in plans {
        meta.set_options_for_root(&plan.path, plan.opts);
        meta.set_volume_of_root(&plan.path, plan.volume.clone());
    }

    // 耐久性顺序不变量（RED-IDX-05）：
    // 1. 激活新代际前先将新旧根并存的 OCR 队列原子落盘（**绝不**提前 compact 删掉旧代仍依赖的旧根缓存）；
    // 2. 持元数据互斥锁原子切换 `meta.json` 激活新代际；
    // 3. 仅在切代成功后，再执行 `compact` 裁剪旧根缓存并落盘。
    commit_index_tail(
        || {
            ocr_queue
                .save()
                .context(crate::i18n::tr_str("保存 OCR 队列状态失败"))
        },
        || {
            #[cfg(test)]
            check_fault(fault, RebuildFault::BeforeActivateMeta)?;
            let _meta_lock = crate::meta::acquire_meta_lock(index_dir)?;
            save_meta(index_dir, &meta)
                .with_context(|| tr!("激活新索引代际失败: {}", staging_dir.display()))
        },
    )?;

    ocr_queue.compact(&roots);
    let _ = ocr_queue.save();

    // 尽力清扫已淘汰的旧代际；失败不影响本次成功结果。
    let _ = cleanup_stale_generations(index_dir);

    Ok(IndexStats {
        indexed,
        skipped,
        skipped_oversize,
        seconds: start.elapsed().as_secs_f64(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuild_index_root_dot_prefixed_dir_is_not_skipped() -> Result<()> {
        // 根目录本身以 "." 开头时，不应触发 dot-prefix 跳过规则——
        // 用户显式指定的扫描起点必须被下钻，否则整棵树静默扫出 0 个文件。
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix(".dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("note.txt"), "hello dowse")?;

        let stats = rebuild_index(index_dir.path(), target_dir.path())?;

        assert_eq!(stats.indexed, 1);
        Ok(())
    }

    /// 进度回调在 `Indexing` 阶段应按 `0 -> 每 PROGRESS_INTERVAL -> total` 的节奏
    /// 触发，且完整覆盖 Scanning -> Indexing -> Committing -> Merging 四个阶段——
    /// 这是浮窗分阶段直播和 CLI 千行打印共用的节奏保证。
    #[test]
    fn rebuild_index_with_progress_reports_every_interval() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::tempdir()?;

        let total = PROGRESS_INTERVAL * 2 + 3;
        for i in 0..total {
            std::fs::write(target_dir.path().join(format!("f{i}.txt")), "内容")?;
        }

        let mut events = Vec::new();
        let stats = rebuild_index_with_progress(index_dir.path(), target_dir.path(), |p| {
            events.push(p);
        })?;

        assert_eq!(stats.indexed, total);
        // 若 Windows Defender 触发瞬时重试，只验证最后一次成功尝试的进度序列。
        let last_attempt_start = events
            .iter()
            .rposition(|e| e.stage == IndexStage::Scanning && e.processed == 0)
            .unwrap_or(0);
        let last_attempt = &events[last_attempt_start..];
        let indexing_counts: Vec<(usize, Option<usize>)> = last_attempt
            .iter()
            .filter(|e| e.stage == IndexStage::Indexing)
            .map(|e| (e.processed, e.total))
            .collect();
        assert_eq!(
            indexing_counts,
            vec![
                (0, Some(total)),
                (PROGRESS_INTERVAL, Some(total)),
                (PROGRESS_INTERVAL * 2, Some(total)),
                (total, Some(total)),
            ],
            "Indexing 阶段应在起点、每个 PROGRESS_INTERVAL 节点以及末尾收尾处上报"
        );
        Ok(())
    }

    /// 文件总数不到一个 PROGRESS_INTERVAL 时，Indexing 阶段只报起点 0 和终点 total，
    /// 不应插入多余的中间节点，但四阶段边界仍然如实上报。
    #[test]
    fn rebuild_index_with_progress_below_interval_reports_stage_boundaries_only() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::tempdir()?;
        std::fs::write(target_dir.path().join("only.txt"), "内容")?;

        let mut events = Vec::new();
        rebuild_index_with_progress(index_dir.path(), target_dir.path(), |p| events.push(p))?;

        let last_attempt_start = events
            .iter()
            .rposition(|e| e.stage == IndexStage::Scanning && e.processed == 0)
            .unwrap_or(0);
        let last_attempt = &events[last_attempt_start..];
        let indexing_counts: Vec<usize> = last_attempt
            .iter()
            .filter(|e| e.stage == IndexStage::Indexing)
            .map(|e| e.processed)
            .collect();
        assert_eq!(indexing_counts, vec![0, 1]);
        assert!(last_attempt.iter().any(|e| e.stage == IndexStage::Scanning));
        assert!(
            last_attempt
                .iter()
                .any(|e| e.stage == IndexStage::Committing)
        );
        assert!(last_attempt.iter().any(|e| e.stage == IndexStage::Merging));
        Ok(())
    }

    /// 锁死 `commit_index_tail` 的顺序不变量：`save_ocr_queue` 必须先于
    /// `commit_writer` 跑完——这正是 rebuild/增量更新两处收尾共用的耐久性
    /// 保证，反过来就会复现"崩溃后图片文字永远进不了索引"的 bug。
    #[test]
    fn commit_index_tail_saves_ocr_queue_before_committing_writer() {
        let order = std::cell::RefCell::new(Vec::new());
        let result = commit_index_tail(
            || {
                order.borrow_mut().push("save_queue");
                Ok(())
            },
            || {
                order.borrow_mut().push("commit_writer");
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert_eq!(order.into_inner(), vec!["save_queue", "commit_writer"]);
    }

    /// 队列保存失败时不该继续提交索引写入——保持"先记账、后落地"的语义，
    /// 不能让一次失败的队列保存之后仍然把索引提交出去。
    #[test]
    fn commit_index_tail_skips_commit_when_queue_save_fails() {
        let order = std::cell::RefCell::new(Vec::new());
        let result = commit_index_tail(
            || {
                order.borrow_mut().push("save_queue");
                anyhow::bail!("模拟保存失败")
            },
            || {
                order.borrow_mut().push("commit_writer");
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(
            order.into_inner(),
            vec!["save_queue"],
            "队列保存失败时不该继续提交索引写入"
        );
    }

    /// 默认规则（20MB 上限）下，一个超限文件应被跳过并单独计进 skipped_oversize，
    /// 正常文件照常收录。用 set_len 造稀疏文件，只撑大小不真写数据。
    /// 依赖进程级全局为默认规则——本 crate 里没有任何测试会把非默认规则灌进全局
    /// （非默认路径都走接收显式规则的 `*_with` 纯函数单测），所以这个断言稳定。
    #[test]
    fn rebuild_counts_oversize_skips_separately() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;

        std::fs::write(target_dir.path().join("normal.txt"), "正常内容 normal")?;
        let big = target_dir.path().join("huge.log");
        let f = std::fs::File::create(&big)?;
        f.set_len(crate::rules::IndexRules::default().max_file_bytes() + 1)?;
        drop(f);

        let stats = rebuild_index(index_dir.path(), target_dir.path())?;
        assert_eq!(stats.indexed, 1, "只有正常文件应被收录");
        assert_eq!(stats.skipped, 1, "超限文件计入总跳过数");
        assert_eq!(stats.skipped_oversize, 1, "超限文件单独计一份明细");
        Ok(())
    }

    /// `walk_index_files_with` 应按传入规则的排除列表整棵跳过目录；不在列表里的
    /// 目录（哪怕是抽出前的默认排除名）正常收录——列表是整体替换语义。
    #[test]
    fn walk_index_files_with_respects_custom_exclude() -> Result<()> {
        let root = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::create_dir_all(root.path().join("build"))?;
        std::fs::create_dir_all(root.path().join("node_modules"))?;
        std::fs::write(root.path().join("keep.txt"), "a")?;
        std::fs::write(root.path().join("build").join("skip.txt"), "b")?;
        std::fs::write(root.path().join("node_modules").join("kept.txt"), "c")?;

        // 自定义规则只排除 build；node_modules 不在列表里，应被收录。
        let rules = std::sync::Arc::new(crate::rules::IndexRules {
            exclude_dirs: vec!["build".into()],
            ..crate::rules::IndexRules::default()
        });
        let mut files: Vec<String> = walk_index_files_with(root.path(), rules)
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, vec!["keep.txt", "kept.txt"]);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn walk_and_rebuild_skip_offline_cloud_placeholders_when_enabled() -> Result<()> {
        use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};
        use windows::core::HSTRING;

        let root = tempfile::Builder::new().prefix("dowse-cloud-").tempdir()?;
        let index_dir = tempfile::tempdir()?;
        let local_doc = root.path().join("local.md");
        let cloud_doc = root.path().join("cloud_only.md");
        let cloud_dir = root.path().join("cloud_dir");
        let nested_in_cloud = cloud_dir.join("nested.md");
        std::fs::create_dir_all(&cloud_dir)?;
        std::fs::write(&local_doc, "local_only_token_alpha")?;
        std::fs::write(&cloud_doc, "cloud_only_token_beta")?;
        std::fs::write(&nested_in_cloud, "cloud_nested_token_gamma")?;

        unsafe {
            SetFileAttributesW(
                &HSTRING::from(cloud_doc.as_os_str()),
                FILE_ATTRIBUTE_OFFLINE,
            )?;
            SetFileAttributesW(
                &HSTRING::from(cloud_dir.as_os_str()),
                FILE_ATTRIBUTE_OFFLINE,
            )?;
        }

        let skip_on = std::sync::Arc::new(crate::rules::IndexRules::default());
        let walked_on: Vec<String> = walk_index_files_with(root.path(), skip_on)
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(walked_on, vec!["local.md"]);

        let skip_off = std::sync::Arc::new(crate::rules::IndexRules {
            skip_cloud_placeholders: false,
            ..crate::rules::IndexRules::default()
        });
        let mut walked_off: Vec<String> = walk_index_files_with(root.path(), skip_off)
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        walked_off.sort();
        assert_eq!(walked_off, vec!["cloud_only.md", "local.md", "nested.md"]);

        let stats = rebuild_index(index_dir.path(), root.path())?;
        assert_eq!(stats.indexed, 1);
        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("local_only_token_alpha", 10)?.len(), 1);
        assert_eq!(searcher.search("cloud_only_token_beta", 10)?.len(), 0);
        assert_eq!(searcher.search("cloud_nested_token_gamma", 10)?.len(), 0);

        crate::rules::save_rules(
            index_dir.path(),
            &crate::rules::IndexRules {
                skip_cloud_placeholders: false,
                ..crate::rules::IndexRules::default()
            },
        )?;
        drop(searcher);
        let stats_all = rebuild_index(index_dir.path(), root.path())?;
        assert_eq!(stats_all.indexed, 3);
        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("cloud_only_token_beta", 10)?.len(), 1);
        assert_eq!(searcher.search("cloud_nested_token_gamma", 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn remove_dir_all_retrying_removes_existing_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("victim");
        std::fs::create_dir_all(&target)?;
        std::fs::write(target.join("f.txt"), "内容")?;

        remove_dir_all_retrying(&target)?;
        assert!(!target.exists());
        Ok(())
    }

    #[test]
    fn rebuild_emits_ordered_stages_with_total_and_final_count() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-stage-").tempdir()?;
        for i in 0..3 {
            std::fs::write(
                target_dir.path().join(format!("doc-{i}.txt")),
                format!("doc {i}"),
            )?;
        }

        let mut events = Vec::new();
        let stats = rebuild_index_with_progress(index_dir.path(), target_dir.path(), |p| {
            events.push(p);
        })?;
        assert_eq!(stats.indexed, 3);

        let last_attempt_start = events
            .iter()
            .rposition(|e| e.stage == IndexStage::Scanning && e.processed == 0)
            .unwrap_or(0);
        let last_attempt = &events[last_attempt_start..];
        let stages: Vec<IndexStage> = last_attempt.iter().map(|e| e.stage).collect();
        let mut deduped = stages.clone();
        deduped.dedup();
        assert_eq!(
            deduped,
            vec![
                IndexStage::Scanning,
                IndexStage::Indexing,
                IndexStage::Committing,
                IndexStage::Merging,
            ],
            "全量重建应严格按 Scanning -> Indexing -> Committing -> Merging 依次上报阶段"
        );
        let first_scan = last_attempt.first().unwrap();
        assert_eq!(first_scan.stage, IndexStage::Scanning);
        assert_eq!(first_scan.total, None);
        let last_indexing = last_attempt
            .iter()
            .rev()
            .find(|e| e.stage == IndexStage::Indexing)
            .unwrap();
        assert_eq!(last_indexing.processed, 3);
        assert_eq!(last_indexing.total, Some(3));
        let merging = last_attempt.last().unwrap();
        assert_eq!(merging.stage, IndexStage::Merging);
        assert_eq!(merging.processed, 3);
        assert_eq!(merging.total, Some(3));
        Ok(())
    }

    #[test]
    fn remove_dir_all_retrying_propagates_non_permission_errors() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let err =
            remove_dir_all_retrying(&missing).expect_err("目录不存在应该报错，不应该重试掩盖");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    /// Issue #52: 确定性故障注入覆盖提交前、校验前、激活前三个断点：
    /// 任一阶段失败都绝不能破坏磁盘上已有的现役索引，且不遗留垃圾暂存目录。
    #[test]
    fn rebuild_all_roots_survives_interruption_and_keeps_offline_roots() -> Result<()> {
        let storage = tempfile::tempdir()?;
        let index_dir = storage.path().join("index");
        let docs = tempfile::Builder::new().prefix("dowse-all-").tempdir()?;
        let (a, b, usb, extra) = (
            docs.path().join("a"),
            docs.path().join("b"),
            docs.path().join("usb"),
            docs.path().join("extra"),
        );
        for (dir, word) in [
            (&a, "apricot"),
            (&b, "blueberry"),
            (&usb, "cherry"),
            (&extra, "damson"),
        ] {
            std::fs::create_dir_all(dir)?;
            std::fs::write(dir.join("doc.md"), word)?;
        }
        let opts = crate::RootOptions {
            respect_gitignore: Some(false),
            ocr_enabled: Some(false),
            ..Default::default()
        };
        rebuild_index(&index_dir, &a)?;
        {
            let mut updater = crate::IndexUpdater::open(&index_dir)?;
            for root in [&b, &usb] {
                crate::index_root_incremental_with_options_and_progress(
                    &index_dir,
                    root,
                    Some(opts),
                    &mut updater,
                    |_| {},
                )?;
            }
        }

        // 升级场景：旧 schema 版本 + 外接盘未插
        let meta_path = storage.path().join("index-meta.json");
        let mut raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta_path)?)?;
        raw["schema_version"] = serde_json::json!(SCHEMA_VERSION - 1);
        std::fs::write(&meta_path, serde_json::to_vec(&raw)?)?;
        let unplugged = docs.path().join("unplugged");
        std::fs::rename(&usb, &unplugged)?;
        let before = std::fs::read(&meta_path)?;

        // 建索引途中被打断（托盘退出/崩溃）：旧元数据一个字节都不能变
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rebuild_all_roots_with_progress(&index_dir, None, |progress| {
                if progress.stage == IndexStage::Committing {
                    panic!("模拟中途退出");
                }
            })
        }));
        assert!(interrupted.is_err());
        assert_eq!(std::fs::read(&meta_path)?, before);

        // 嵌套新根在动手前就拒绝
        std::fs::create_dir_all(a.join("nested"))?;
        assert!(
            rebuild_all_roots_with_progress(&index_dir, Some((&a.join("nested"), None)), |_| {})
                .is_err()
        );
        assert_eq!(std::fs::read(&meta_path)?, before);

        let result = rebuild_all_roots_with_progress(&index_dir, Some((&extra, None)), |_| {})?;
        assert_eq!(result.stats.indexed, 3);
        assert_eq!(result.rebuilt_roots.len(), 3);
        assert_eq!(result.offline_roots.len(), 1);
        assert_eq!(crate::registered_roots(&index_dir)?.len(), 4);
        assert_eq!(crate::root_options_for(&index_dir, &b)?, opts);
        assert_eq!(crate::root_options_for(&index_dir, &usb)?, opts);
        {
            let searcher = crate::Searcher::open(&index_dir)?;
            for word in ["apricot", "blueberry", "damson"] {
                assert_eq!(searcher.search(word, 10)?.len(), 1, "{word}");
            }
        }

        // 外接盘插回后，常规对账即可补齐
        std::fs::rename(&unplugged, &usb)?;
        let mut updater = crate::IndexUpdater::open(&index_dir)?;
        let registered_usb = result.offline_roots[0].clone();
        crate::reconcile(&registered_usb, &mut updater)?;
        drop(updater);
        let searcher = crate::Searcher::open(&index_dir)?;
        assert_eq!(searcher.search("cherry", 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn crash_safe_rebuild_preserves_last_known_good_index_across_all_fault_points() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let v1_docs = tempfile::Builder::new().prefix("dowse-v1-").tempdir()?;
        let v2_docs = tempfile::Builder::new().prefix("dowse-v2-").tempdir()?;
        std::fs::write(v1_docs.path().join("v1.md"), "last_known_good_token_v1")?;
        std::fs::write(v2_docs.path().join("v2.md"), "uncommitted_token_v2")?;

        rebuild_index(index_dir.path(), v1_docs.path())?;

        for fault in [
            RebuildFault::BeforeCommit,
            RebuildFault::AfterCommitBeforeValidate,
            RebuildFault::AfterValidateBeforeActivate,
        ] {
            let err = rebuild_index_inner(
                index_dir.path(),
                v2_docs.path(),
                crate::meta::RootOptions::default(),
                |_| {},
                Some(fault),
            )
            .expect_err("注入故障应让重建失败");
            assert!(err.to_string().contains("injected rebuild fault"));

            // 现役 v1 索引仍然完全可打开、可搜索，且根目录仍指向 v1_docs。
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.num_docs(), 1);
            assert_eq!(searcher.search("last_known_good_token_v1", 10)?.len(), 1);
            assert_eq!(searcher.search("uncommitted_token_v2", 10)?.len(), 0);
            assert_eq!(
                crate::registered_roots(index_dir.path())?,
                vec![v1_docs.path().canonicalize()?]
            );

            // 失败的暂存目录已被及时清理，只保留唯一激活代际。
            let gen_count =
                std::fs::read_dir(index_dir.path().join(crate::meta::GENERATIONS_SUBDIR))?.count();
            assert_eq!(gen_count, 1, "故障点 {fault:?} 不应遗留多个代际目录");
        }
        Ok(())
    }

    /// Issue #52: 模拟硬崩溃残留未清理的暂存代际目录；重启后读取现役索引不受影响，
    /// 启动清理（`cleanup_stale_generations`）应精准清除废弃暂存而不碰现役代际。
    #[test]
    fn abandoned_staging_generation_is_cleaned_without_touching_active() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-stale-").tempdir()?;
        std::fs::write(docs.path().join("live.md"), "active_generation_token")?;
        rebuild_index(index_dir.path(), docs.path())?;

        let abandoned = generation_dir(index_dir.path(), "gen-abandoned-crash-0");
        std::fs::create_dir_all(&abandoned)?;
        std::fs::write(abandoned.join("partial.seg"), b"half-written")?;

        let removed = cleanup_stale_generations(index_dir.path());
        assert_eq!(removed, 1);
        assert!(!abandoned.exists());

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("active_generation_token", 10)?.len(), 1);
        Ok(())
    }

    /// Issue #52: 旧只读 Searcher 仍打开着上一代 mmap 句柄时，全量重建照常完成激活、
    /// 新 Searcher 立即读到新代际；释放旧句柄后清扫仅留唯一现役代际。
    #[test]
    fn rebuild_succeeds_while_previous_searcher_is_open_and_activates_single_generation()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let v1_docs = tempfile::Builder::new()
            .prefix("dowse-live-v1-")
            .tempdir()?;
        let v2_docs = tempfile::Builder::new()
            .prefix("dowse-live-v2-")
            .tempdir()?;
        std::fs::write(v1_docs.path().join("old.md"), "generation_one_marker")?;
        std::fs::write(v2_docs.path().join("new.md"), "generation_two_marker")?;

        rebuild_index(index_dir.path(), v1_docs.path())?;
        let old_searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(old_searcher.search("generation_one_marker", 10)?.len(), 1);

        // 旧 Searcher 保持打开（持有旧代际 mmap 句柄）期间完成全量重建。
        let stats = rebuild_index(index_dir.path(), v2_docs.path())?;
        assert_eq!(stats.indexed, 1);

        // 旧 Searcher 仍可读旧快照不崩；新 Searcher 立即读到新代际。
        assert_eq!(old_searcher.search("generation_one_marker", 10)?.len(), 1);
        let new_searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(new_searcher.search("generation_two_marker", 10)?.len(), 1);
        assert_eq!(new_searcher.search("generation_one_marker", 10)?.len(), 0);

        drop(old_searcher);
        let _ = cleanup_stale_generations(index_dir.path());
        let gen_count =
            std::fs::read_dir(index_dir.path().join(crate::meta::GENERATIONS_SUBDIR))?.count();
        assert_eq!(gen_count, 1, "释放旧句柄清扫后应只保留唯一现役代际");
        Ok(())
    }

    /// Issue #52: 旧版平铺索引（meta.active_generation == None）可无痛打开，重跑
    /// 全量重建后平滑升级到代际布局并清扫根目录残留平铺文件。
    #[test]
    fn legacy_flat_index_remains_readable_and_upgrades_cleanly_on_rebuild() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-flat-").tempdir()?;
        std::fs::write(docs.path().join("flat.md"), "legacy_flat_marker")?;

        // 手工构造一份旧版平铺索引（tantivy 文件直接放在 index_dir 根，meta 无 active_generation）。
        let (schema, fields) = build_schema();
        let flat_idx = Index::create_in_dir(index_dir.path(), schema)?;
        register_tokenizers(&flat_idx);
        let mut writer = flat_idx.writer(50 * 1024 * 1024)?;
        let rules = crate::rules::IndexRules::default();
        add_file_document_with(
            &writer,
            &fields,
            &docs.path().join("flat.md"),
            index_dir.path(),
            &rules,
        )?;
        writer.commit()?;
        writer.wait_merging_threads()?;
        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION,
                roots: vec![docs.path().to_path_buf()],
                usn_cursors: HashMap::new(),
                active_generation: None,
                root_options: HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;

        let legacy_searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(legacy_searcher.search("legacy_flat_marker", 10)?.len(), 1);
        drop(legacy_searcher);

        // 全量重建升级到代际布局，根目录平铺文件被清扫，只保留 generations/。
        std::fs::write(
            docs.path().join("upgraded.md"),
            "generational_upgraded_marker",
        )?;
        rebuild_index(index_dir.path(), docs.path())?;

        let upgraded_searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(upgraded_searcher.num_docs(), 2);
        assert_eq!(
            upgraded_searcher
                .search("generational_upgraded_marker", 10)?
                .len(),
            1
        );
        let top_entries: Vec<String> = std::fs::read_dir(index_dir.path())?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(top_entries, vec![crate::meta::GENERATIONS_SUBDIR]);
        Ok(())
    }

    /// Issue #52: 重建期间并发新增的文件在激活后经由 reconcile 补齐，不丢失变更。
    #[test]
    fn concurrent_file_created_during_rebuild_is_captured_by_post_activation_reconcile()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-conc-").tempdir()?;
        std::fs::write(docs.path().join("initial.md"), "initial_rebuild_doc")?;

        let late_file = docs.path().join("created_during_rebuild.md");
        let created = std::cell::Cell::new(false);
        rebuild_index_with_progress(index_dir.path(), docs.path(), |p| {
            if p.stage == IndexStage::Indexing && !created.get() {
                created.set(true);
                let _ = std::fs::write(&late_file, "concurrent_edit_during_rebuild_token");
            }
        })?;

        let mut updater = crate::IndexUpdater::open(index_dir.path())?;
        let recon = crate::reconcile(docs.path(), &mut updater)?;
        drop(updater);
        assert!(recon.added >= 1, "并发新增文件应被激活后的对账捕获");

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(
            searcher
                .search("concurrent_edit_during_rebuild_token", 10)?
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn walk_index_files_with_respects_gitignore_and_dowseignore() -> Result<()> {
        let root = tempfile::Builder::new()
            .prefix("dowse-walk-ig-")
            .tempdir()?;
        std::fs::create_dir_all(root.path().join("outputs"))?;
        std::fs::write(root.path().join(".gitignore"), "*.log\noutputs/\n")?;
        std::fs::write(root.path().join(".dowseignore"), "*.csv\n!keep.log\n")?;
        std::fs::write(root.path().join("keep.md"), "ok")?;
        std::fs::write(root.path().join("drop.log"), "gitignored")?;
        std::fs::write(root.path().join("keep.log"), "rescued by dowseignore")?;
        std::fs::write(root.path().join("dump.csv"), "dowseignored")?;
        std::fs::write(root.path().join("outputs/export.json"), "gitignored dir")?;

        let on = std::sync::Arc::new(crate::rules::IndexRules::default());
        let mut files_on: Vec<String> = walk_index_files_with(root.path(), on)
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect();
        files_on.sort();
        assert_eq!(files_on, vec!["keep.log", "keep.md"]);

        let off = std::sync::Arc::new(crate::rules::IndexRules {
            respect_gitignore: false,
            ..crate::rules::IndexRules::default()
        });
        let mut files_off: Vec<String> = walk_index_files_with(root.path(), off)
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect();
        files_off.sort();
        // 关闭 respect_gitignore 后 .gitignore 失效，但 .dowseignore 依然生效
        assert_eq!(
            files_off,
            vec!["drop.log", "export.json", "keep.log", "keep.md"]
        );
        Ok(())
    }

    #[test]
    fn rebuild_respects_exclude_exts_max_text_file_mb_and_dowseignore() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-anti-pollute-")
            .tempdir()?;

        crate::rules::save_rules(
            index_dir.path(),
            &crate::rules::IndexRules {
                exclude_exts: vec!["csv".into(), "png".into()],
                max_file_mb: 20,
                max_text_file_mb: Some(1),
                ..crate::rules::IndexRules::default()
            },
        )?;

        std::fs::write(root.path().join(".dowseignore"), "scratch_dump.json\n")?;
        std::fs::write(root.path().join("guide.md"), "anti_pollution_guide_ok")?;
        std::fs::write(root.path().join("data.csv"), "csv_should_be_excluded")?;
        std::fs::write(root.path().join("shot.png"), b"not-even-queued-png")?;
        std::fs::write(root.path().join("scratch_dump.json"), r#"{"ignored":true}"#)?;

        let big_log = root.path().join("huge.log");
        let f = std::fs::File::create(&big_log)?;
        f.set_len(2 * 1024 * 1024)?;
        drop(f);

        let stats = rebuild_index(index_dir.path(), root.path())?;
        assert_eq!(stats.indexed, 1, "只应收录 guide.md");
        assert_eq!(stats.skipped_oversize, 1, "huge.log 应计入纯文本超限跳过");

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("anti_pollution_guide_ok", 10)?.len(), 1);
        assert!(searcher.search("csv_should_be_excluded", 10)?.is_empty());
        assert!(searcher.search("shot.png", 10)?.is_empty());
        assert!(searcher.search("scratch_dump", 10)?.is_empty());
        assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 0);
        Ok(())
    }

    #[test]
    fn rebuild_with_root_options_disables_ocr_and_applies_ignore_patterns() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-root-opts-")
            .tempdir()?;

        crate::rules::save_rules(
            index_dir.path(),
            &crate::rules::IndexRules {
                ignore_patterns: vec!["*.min.js".into()],
                ..crate::rules::IndexRules::default()
            },
        )?;

        std::fs::write(root.path().join("app.rs"), "pub fn code_root_marker() {}")?;
        std::fs::write(root.path().join("bundle.min.js"), "minified_js_noise")?;
        std::fs::write(root.path().join("diagram.png"), b"png-data")?;

        let opts = crate::meta::RootOptions {
            respect_gitignore: Some(true),
            ocr_enabled: Some(false),
            ..Default::default()
        };
        let stats =
            rebuild_index_with_options_and_progress(index_dir.path(), root.path(), opts, |_| {})?;
        assert_eq!(
            stats.indexed, 1,
            "只应收录 app.rs（跳过 *.min.js 与禁用 OCR 的图片）"
        );

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("code_root_marker", 10)?.len(), 1);
        assert!(searcher.search("minified_js_noise", 10)?.is_empty());
        assert!(searcher.search("diagram.png", 10)?.is_empty());
        assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 0);
        assert_eq!(
            crate::meta::root_options_for(index_dir.path(), root.path())?,
            opts
        );
        Ok(())
    }

    #[test]
    fn finish_rebuild_activation_failure_preserves_old_root_ocr_cache() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let v1_docs = tempfile::Builder::new().prefix("dowse-ocr-v1-").tempdir()?;
        let v2_docs = tempfile::Builder::new().prefix("dowse-ocr-v2-").tempdir()?;
        let v1_img = v1_docs.path().join("v1.png");
        std::fs::write(&v1_img, b"fake-v1-png")?;
        std::fs::write(v2_docs.path().join("v2.md"), "v2_text")?;

        rebuild_index(index_dir.path(), v1_docs.path())?;
        let v1_img_canon = v1_img.canonicalize()?;
        let (mtime, size) = file_stat(&v1_img_canon).unwrap();
        let queue = OcrQueue::for_index_dir(index_dir.path());
        while queue.pop_pending().is_some() {}
        queue.mark_processed(
            v1_img_canon.clone(),
            mtime,
            size,
            "v1_preserved_ocr_cache".to_string(),
        );
        queue.save()?;

        // 在 save_meta 激活新代际前一刻（ocr_queue.save() 已经跑完之后）注入故障：
        // 旧代际仍处于现役状态，其旧根 v1_docs 的 OCR 缓存绝不能被提前 compact 删掉！
        let err = rebuild_index_inner(
            index_dir.path(),
            v2_docs.path(),
            crate::meta::RootOptions::default(),
            |_| {},
            Some(RebuildFault::BeforeActivateMeta),
        )
        .expect_err("BeforeActivateMeta 应中止切代");
        assert!(err.to_string().contains("BeforeActivateMeta"));

        let reloaded_queue = OcrQueue::for_index_dir(index_dir.path());
        assert_eq!(
            reloaded_queue
                .cached_content(&v1_img_canon, mtime, size)
                .as_deref(),
            Some("v1_preserved_ocr_cache"),
            "切代失败时旧根的 OCR 缓存必须在磁盘上完整保留"
        );
        Ok(())
    }

    #[test]
    fn writer_lock_blocks_concurrent_rebuild_while_updater_is_open() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let docs = tempfile::Builder::new().prefix("dowse-wlock-").tempdir()?;
        std::fs::write(docs.path().join("a.md"), "hello")?;
        rebuild_index(index_dir.path(), docs.path())?;

        let updater = crate::IndexUpdater::open(index_dir.path())?;
        let err = rebuild_index(index_dir.path(), docs.path())
            .expect_err("IndexUpdater 持有写锁期间 rebuild_index 必须立即拒绝");
        assert!(
            crate::is_writer_lock_busy(&err),
            "应可被 is_writer_lock_busy 识别，实际: {err:#}"
        );
        assert!(
            crate::IndexUpdater::open(index_dir.path()).is_err(),
            "同一索引不能同时打开第二个 IndexUpdater"
        );

        drop(updater);
        // 释放 updater 后写锁即刻归还，rebuild_index 正常通过。
        let stats = rebuild_index(index_dir.path(), docs.path())?;
        assert_eq!(stats.indexed, 1);
        Ok(())
    }
}
