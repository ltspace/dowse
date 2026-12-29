//! 全量重建的共享实现：浮窗"选目录建索引"按钮、托盘"重建索引"、托盘
//! "更改索引文件夹…" 三个入口都走 `perform_rebuild`，保证进度事件/状态更新/
//! 托盘 tooltip/搜索状态切换的行为完全一致，不会出现"这个入口忘了更新
//! 某一处状态"的偏差（症状 5：选完目录之后要能看得见、改得了）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::config::ConfigState;
use crate::indexing_status::IndexingStatus;
use crate::state::SearchState;
use crate::watcher::WatchController;

/// 文本阶段的终态快照事件。重建进度和 Tauri command 返回值分属两条 IPC
/// 通道，最后一条 progress 可能晚于 invoke 返回抵达前端；终态必须再走一次
/// 与 progress 相同的事件通道，保证它排在本轮全部 progress 之后。
pub const INDEXING_SETTLED_EVENT: &str = "dowse://indexing-settled";

pub(crate) fn emit_indexing_settled(app: &AppHandle) {
    let snapshot = app.state::<IndexingStatus>().snapshot();
    let _ = app.emit(INDEXING_SETTLED_EVENT, snapshot);
}

/// 将当前 `index_dir` 中已注册的所有索引根目录动态放行到 Tauri `assetProtocol` 白名单
/// （同时放行原始注册路径与 `display_path` 剥除 `\\?\` 前缀后的路径），使图片预览
/// `convertFileSrc` 仅能读取已收录根目录内部资源，严防越权读取索引外敏感目录（如 `.ssh`）。
pub fn sync_asset_protocol_roots(app: &AppHandle, index_dir: &Path) {
    let Ok(roots) = dowse::registered_roots(index_dir) else {
        return;
    };
    let scope = app.asset_protocol_scope();
    for root in roots {
        let _ = scope.allow_directory(&root, true);
        let clean = dowse::display_path(&root.to_string_lossy());
        let _ = scope.allow_directory(Path::new(&clean), true);
    }
}

/// 将 `IndexingStatus` 的 OCR 阶段与当前 `index_dir` 磁盘 `OcrQueue::pending_len()` 对齐：
/// - `pending > 0`：进入/刷新 OCR 进度并广播 `dowse://ocr-progress` + `dowse://indexing-settled`；
/// - `pending == 0`：立即重置为空闲并广播 `dowse://ocr-progress`(0) + `dowse://indexing-settled`。
///
/// 供移除根、迁移存储与冷启动恢复监听统一收尾，消除残留半截 OCR 进度卡死。
pub fn sync_ocr_indexing_status(app: &AppHandle, index_dir: &Path) {
    let pending = dowse::OcrQueue::for_index_dir(index_dir).pending_len();
    let status = app.state::<IndexingStatus>();
    if pending > 0 {
        status.sync_ocr_pending_from_queue(pending);
        let _ = app.emit("dowse://ocr-progress", pending);
        emit_indexing_settled(app);
    } else {
        status.reset_idle();
        let _ = app.emit("dowse://ocr-progress", 0usize);
        emit_indexing_settled(app);
    }
    crate::tray::refresh_tooltip(app);
}

/// 防止"重建索引"/"更改索引文件夹"/浮窗按钮三个入口并发触发重建——全量重建
/// 期间旧索引目录会被删掉重建，重叠执行会互相踩踏（Windows 删目录、tantivy
/// 写入端都不是可重入的）。
#[derive(Clone)]
pub struct RebuildGuard(Arc<AtomicBool>);

struct RebuildPermit(RebuildGuard);

impl Drop for RebuildPermit {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl RebuildGuard {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    /// 尝试拿到独占重建权，已经有一次在跑就返回 false（调用方据此提示用户
    /// "已有一次建索引在进行中"，而不是让两次重建互相踩踏）。
    pub fn try_begin(&self) -> bool {
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn end(&self) {
        self.0.store(false, Ordering::Release);
    }

    /// Keep filesystem work and watcher/OCR joins off the window and async-runtime
    /// threads. The worker owns the permit, so dropping the IPC future cannot
    /// unlock an operation that is still running. Unwinding also releases it.
    pub async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        if !self.try_begin() {
            return Err("已有一次建索引正在进行中，请稍候".to_string());
        }
        let permit = RebuildPermit(self.clone());
        tauri::async_runtime::spawn_blocking(move || {
            let _permit = permit;
            operation()
        })
        .await
        .map_err(|err| format!("索引后台任务异常: {err}"))?
    }
}

#[derive(Serialize, Clone)]
pub struct IndexProgressDto {
    pub stage: String,
    pub processed: usize,
    pub total: Option<usize>,
    pub path: String,
}

fn emit_text_progress(app: &AppHandle, progress: dowse::IndexProgress) {
    let stage = progress.stage.as_str();
    let display_path = if progress.path.as_os_str().is_empty() {
        String::new()
    } else {
        dowse::display_path(&progress.path.to_string_lossy())
    };
    app.state::<IndexingStatus>().set_text_progress(
        stage,
        progress.processed,
        progress.total,
        display_path.clone(),
    );
    let _ = app.emit(
        "dowse://rebuild-progress",
        IndexProgressDto {
            stage: stage.to_string(),
            processed: progress.processed,
            total: progress.total,
            path: display_path,
        },
    );
    crate::tray::refresh_tooltip(app);
}

#[derive(Serialize)]
pub struct IndexStatsDto {
    pub indexed: usize,
    pub skipped: usize,
    pub seconds: f64,
    /// 建索引期间发现、还没识别完的图片数——OCR 是独立的后台低优先级管线，
    /// 全量重建结束时这些图片大概率还在排队。前端不再只拿它当一次性快照
    /// 展示：`dowse://ocr-progress` 事件 + `indexing_status` 查询命令会在
    /// 队列消化过程中持续刷新这个数字（v0.6.1 之前它是静态的，永远不变）。
    pub ocr_pending: usize,
    /// `skipped` 里因单文件体积超过规则里的 `max_file_mb` 上限而被跳过的
    /// 那一部分——索引规则面板保存新的体积上限后，用户点"立即重建"，这个
    /// 数字让他们看得见新规则是否真的生效了（而不是自己去猜哪些文件被跳过）。
    /// `None` 表示这条路径拿不到这份明细：托盘单根重建（`rebuild_root`）走的
    /// 是 `dowse::AddRootStats`，只有 `indexed`/`skipped` 两个字段，没有细分
    /// 超限跳过这一档（跟全量重建/`add_root` 用的 `dowse::IndexStats` 不是
    /// 同一个结构体——`add_root` 已切到 `index_root_incremental_with_progress`，
    /// 这条路径能拿到明细，见 `perform_add_root`）。宁可缺省成"不知道"也不
    /// 编一个假的 0 出来，避免误导成"这次没有文件超限"。
    pub skipped_oversize: Option<usize>,
}

/// 移除根的结果，托盘"移除"动作用；跟 `IndexStatsDto` 分开成一份独立的
/// DTO——移除没有"收录/跳过"这两个概念，硬凑共用字段会让字段名词不达意。
#[derive(Serialize, Clone, Copy)]
pub struct RemoveRootStatsDto {
    pub removed: usize,
}

/// 千分位分隔，托盘 tooltip/菜单文案里数字过万时更易读（"15,287"）。
pub fn format_count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i != 0 && i.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// 校验一次全量重建（`rebuild_index`）是否允许执行，防止在已有索引根的情况下
/// 误走全量覆盖路径把用户其它已建好的目录整批抹掉（Issue #80）。
///
/// 允许全量重建的合法前提只有四类：
/// - 还没有索引元数据（首次建索引）；
/// - 元数据损坏或 schema 版本落后（必须重建）；
/// - 当前已注册根列表为空（没有可被误删的已有目录）；
/// - 当前恰好只有 1 个已注册根，且目标目录就是它自己（设置面板"立即重建"）。
///
/// 其余情况（已有多个根，或已有单根但目标换成另一目录，或读取元数据本身遇到
/// 权限/锁占用等 I/O 错误）一律拒绝全量覆盖。
pub fn ensure_rebuild_target_allowed(index_dir: &Path, target: &Path) -> Result<(), String> {
    let check_roots = |roots: Vec<PathBuf>| -> Result<(), String> {
        if roots.is_empty() || (roots.len() == 1 && dowse::same_root_path(&roots[0], target)) {
            Ok(())
        } else {
            Err(format!(
                "当前已有 {} 个索引目录，全量重建会清空已有索引。请先恢复重建现有全部目录，或使用「添加文件夹」追加目录。",
                roots.len()
            ))
        }
    };
    match dowse::inspect_index_meta(index_dir) {
        Ok(dowse::IndexMetaState::Missing) => Ok(()),
        Ok(dowse::IndexMetaState::NeedsRebuild) => {
            match dowse::recoverable_roots_from_meta(index_dir) {
                Ok(Some(roots)) => check_roots(roots),
                Ok(None) => Ok(()),
                Err(err) => Err(err.to_string()),
            }
        }
        Ok(dowse::IndexMetaState::Valid(roots)) => check_roots(roots),
        Err(err) => Err(err.to_string()),
    }
}

/// 读取当前已注册的索引根目录；若处于 `NeedsRebuild`（schema 升级或代际目录丢失损坏），
/// 回退读取 `index-meta.json` 中的历史根目录列表，防止界面误判为零根目录冷启动抹掉多根配置。
pub(crate) fn effective_or_recoverable_roots(index_dir: &Path) -> Vec<PathBuf> {
    match dowse::registered_roots(index_dir) {
        Ok(roots) => roots,
        Err(_) => dowse::recoverable_roots_from_meta(index_dir)
            .ok()
            .flatten()
            .unwrap_or_default(),
    }
}

/// 全量重建的完整流程：停旧监听 → 建索引（文本阶段，进度实时推给前端/托盘）
/// → 换新 Searcher → 记住目标目录 → 重新挂监听（含 OCR 后台管线，OCR 阶段
/// 进度接续推送）。调用方负责 `RebuildGuard` 的独占权（本函数不重入判断），
/// 失败时把 `IndexingStatus`/托盘状态都清干净，不留半截进度。
pub fn perform_rebuild_with_options(
    app: &AppHandle,
    target: PathBuf,
    root_opts: dowse::RootOptions,
) -> Result<IndexStatsDto, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;

    app.state::<WatchController>().stop();
    app.state::<IndexingStatus>().begin_text();
    crate::tray::set_busy(app, true);
    crate::tray::refresh_tooltip(app);

    let app_for_progress = app.clone();
    let rebuild_result = dowse::rebuild_index_with_options_and_progress(
        &index_dir,
        &target,
        root_opts,
        move |progress| {
            emit_text_progress(&app_for_progress, progress);
        },
    );

    let stats = match rebuild_result {
        Ok(stats) => stats,
        Err(err) => {
            app.state::<IndexingStatus>().reset_idle();
            emit_indexing_settled(app);
            crate::tray::set_busy(app, false);
            crate::tray::refresh_tooltip(app);
            return Err(err.to_string());
        }
    };

    // 在 watch.start 挪走 index_dir 之前先问一次 OCR 队列——两者用的是同一个
    // index_dir，问完这次调用就不再需要它了。
    let ocr_pending = dowse::OcrQueue::for_index_dir(&index_dir).pending_len();

    let new_searcher = match dowse::Searcher::open(&index_dir) {
        Ok(searcher) => searcher,
        Err(err) => {
            app.state::<IndexingStatus>().reset_idle();
            emit_indexing_settled(app);
            crate::tray::set_busy(app, false);
            crate::tray::refresh_tooltip(app);
            return Err(err.to_string());
        }
    };
    app.state::<SearchState>().replace(&index_dir, new_searcher);
    sync_asset_protocol_roots(app, &index_dir);
    // 旧 Searcher 已释放其 mmap 句柄，此时再次清扫淘汰的旧索引代际，避免 Windows
    // 下重建瞬间因旧只读句柄未释而残留上一代目录（Issue #52）。
    let _ = dowse::cleanup_stale_generations(&index_dir);
    let _ = app.state::<ConfigState>().set_target_dir(target.clone());

    // 重建完盯住新索引根，重新挂上"对账 + 实时监听"（含 OCR 后台管线）。
    app.state::<WatchController>()
        .start(app.clone(), index_dir, vec![target]);

    app.state::<IndexingStatus>().begin_ocr(ocr_pending);
    emit_indexing_settled(app);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_menu(app);
    crate::tray::refresh_tooltip(app);

    Ok(IndexStatsDto {
        indexed: stats.indexed,
        skipped: stats.skipped,
        seconds: stats.seconds,
        ocr_pending,
        skipped_oversize: Some(stats.skipped_oversize),
    })
}

/// 添加/移除根失败时的收尾：建索引状态回 idle、解除托盘忙碌态，用现有（没被
/// 这次失败操作动过）的 roots 把常驻监听接回去——不能因为一次失败（最常见
/// 就是嵌套校验没过）就让整个应用停摆监听。验收清单第 3 条"拒绝且提示清晰"
/// 隐含的要求是：拒绝之后应用其它一切照常，不止是弹个错误提示那么简单。
///
/// 跟 `perform_rebuild` 的失败分支不共用这个收尾：全量重建失败时旧索引目录
/// 可能已经被删掉、新索引还没建完，此时重新挂监听没有意义（`registered_roots`
/// 大概率也读不到）；而添加/移除根从不删除现有索引，失败时 meta 里的 roots
/// 还是最后一次成功状态，重新挂监听是安全且必要的。
pub(crate) fn restart_watch_after_root_op(app: &AppHandle, index_dir: &Path) {
    if let Ok(roots) = dowse::registered_roots(index_dir) {
        app.state::<WatchController>()
            .start(app.clone(), index_dir.to_path_buf(), roots);
    }
}

pub(crate) fn fail_root_op<T>(app: &AppHandle, index_dir: &Path, err: String) -> Result<T, String> {
    app.state::<IndexingStatus>().reset_idle();
    emit_indexing_settled(app);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_tooltip(app);
    restart_watch_after_root_op(app, index_dir);
    Err(err)
}

/// 添加一个根：跟 `perform_rebuild` 共用"停旧监听 → 操作 → 换新 Searcher →
/// 重新挂监听"的节奏和进度事件（`dowse://rebuild-progress`）/状态机制
/// （`IndexingStatus`），但操作本身走
/// `dowse::index_root_incremental_with_progress`——不删现有索引，只对新根
/// 做一次增量补扫（设计文档"核心操作语义"）。
///
/// 跟旧版 `dowse::add_root_with_progress`（固定 walkdir 遍历）的区别：这条
/// 新路径跟全量重建共用同一套卷能力探测——NTFS + 管理员权限时走 MFT 快速
/// 枚举，拿不到就退回 walkdir——并且返回 [`dowse::IndexStats`]（多一份
/// `skipped_oversize` 明细），跟 `perform_rebuild` 的报告口径完全对齐，不再
/// 是 `AddRootStats` 那种"拿不到超限明细"的缺省态。CLI `dowse add`
/// （`crates/dowse/src/bin/dowse/main.rs` 的 `add_root_cmd`）已经走这条路径，
/// 这里只是把 GUI 也切过去，两边报告风格保持一致。
///
/// 现开一个 `IndexUpdater::open`：`WatchController::stop()` 已经 join 完常驻
/// 监听线程，它那份 `IndexUpdater` 连同索引写入端句柄一起释放了，这里开一份
/// 新的不会跟谁抢锁（跟 `perform_rebuild` 让 `rebuild_index_with_progress`
/// 内部自己开写入端是同一个前提条件）。
pub fn perform_add_root_with_options(
    app: &AppHandle,
    target: PathBuf,
    root_opts: Option<dowse::RootOptions>,
) -> Result<IndexStatsDto, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;

    app.state::<WatchController>().stop();
    app.state::<IndexingStatus>().begin_text();
    crate::tray::set_busy(app, true);
    crate::tray::refresh_tooltip(app);

    let mut updater = match dowse::IndexUpdater::open(&index_dir) {
        Ok(updater) => updater,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };

    let app_for_progress = app.clone();
    let add_result = dowse::index_root_incremental_with_options_and_progress(
        &index_dir,
        &target,
        root_opts,
        &mut updater,
        move |progress| {
            emit_text_progress(&app_for_progress, progress);
        },
    );
    // 写入端用完立刻放掉——下面开只读 Searcher/重新挂监听都要求索引目录
    // 没有活着的 IndexWriter 占着（同 CLI add_root_cmd 的写入端互斥约束：
    // 补扫用完必须先 drop IndexUpdater，OCR 才能跟着走；GUI 这里 OCR 走的是
    // 后台 worker 池而不是同步 drain，但"先 drop 写入端"这条约束一样适用，
    // 因为下面的 Searcher::open / WatchController::start 都要求索引目录没有
    // 活着的 IndexWriter）。
    drop(updater);

    let stats = match add_result {
        Ok(stats) => stats,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };

    let ocr_pending = dowse::OcrQueue::for_index_dir(&index_dir).pending_len();

    let new_searcher = match dowse::Searcher::open(&index_dir) {
        Ok(searcher) => searcher,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };
    app.state::<SearchState>().replace(&index_dir, new_searcher);
    sync_asset_protocol_roots(app, &index_dir);

    restart_watch_after_root_op(app, &index_dir);

    app.state::<IndexingStatus>().begin_ocr(ocr_pending);
    emit_indexing_settled(app);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_menu(app);
    crate::tray::refresh_tooltip(app);

    Ok(IndexStatsDto {
        indexed: stats.indexed,
        skipped: stats.skipped,
        seconds: stats.seconds,
        ocr_pending,
        skipped_oversize: Some(stats.skipped_oversize),
    })
}

/// 移除一个根：前缀圈选删文档 + OCR 队列 compact + roots 移除（设计文档
/// "核心操作语义"）。跟添加根共用同一套停监听/重挂监听节奏，但这是一次
/// 批量删除，没有"逐文件进度"可直播，不接 `dowse://rebuild-progress`。
pub fn perform_remove_root(app: &AppHandle, root: PathBuf) -> Result<RemoveRootStatsDto, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;

    app.state::<WatchController>().stop();
    crate::tray::set_busy(app, true);
    crate::tray::refresh_tooltip(app);

    let mut updater = match dowse::IndexUpdater::open(&index_dir) {
        Ok(updater) => updater,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };
    let remove_result = dowse::remove_root(&index_dir, &root, &mut updater);
    drop(updater);

    let stats = match remove_result {
        Ok(stats) => stats,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };

    let new_searcher = match dowse::Searcher::open(&index_dir) {
        Ok(searcher) => searcher,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };
    app.state::<SearchState>().replace(&index_dir, new_searcher);
    sync_asset_protocol_roots(app, &index_dir);

    restart_watch_after_root_op(app, &index_dir);
    sync_ocr_indexing_status(app, &index_dir);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_menu(app);
    crate::tray::refresh_tooltip(app);

    Ok(RemoveRootStatsDto {
        removed: stats.removed,
    })
}

/// 重建单根 = 移除根 + 添加根的组合（设计文档"核心操作语义"），托盘每根
/// 子菜单的"重建"动作用。跟 `perform_add_root` 几乎一样的节奏，唯一区别是
/// 操作本身换成 `dowse::rebuild_root_with_progress`。
pub fn perform_rebuild_root(app: &AppHandle, root: PathBuf) -> Result<IndexStatsDto, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    let start = Instant::now();

    app.state::<WatchController>().stop();
    app.state::<IndexingStatus>().begin_text();
    crate::tray::set_busy(app, true);
    crate::tray::refresh_tooltip(app);

    let mut updater = match dowse::IndexUpdater::open(&index_dir) {
        Ok(updater) => updater,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };

    let app_for_progress = app.clone();
    let rebuild_result =
        dowse::rebuild_root_with_progress(&index_dir, &root, &mut updater, move |progress| {
            emit_text_progress(&app_for_progress, progress);
        });
    drop(updater);

    let stats = match rebuild_result {
        Ok(stats) => stats,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };

    let ocr_pending = dowse::OcrQueue::for_index_dir(&index_dir).pending_len();

    let new_searcher = match dowse::Searcher::open(&index_dir) {
        Ok(searcher) => searcher,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };
    app.state::<SearchState>().replace(&index_dir, new_searcher);
    sync_asset_protocol_roots(app, &index_dir);

    restart_watch_after_root_op(app, &index_dir);

    app.state::<IndexingStatus>().begin_ocr(ocr_pending);
    emit_indexing_settled(app);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_menu(app);
    crate::tray::refresh_tooltip(app);

    Ok(IndexStatsDto {
        indexed: stats.indexed,
        skipped: stats.skipped,
        seconds: start.elapsed().as_secs_f64(),
        ocr_pending,
        skipped_oversize: None,
    })
}

/// 将前端传入的目录参数解析回 `meta.json` 中登记的**原样** `PathBuf`。
/// `dowse::remove_root` 按 `meta.roots` 精确匹配（且允许目标目录已从磁盘删除），
/// 先尝试字面相等、再退回 `dowse::same_root_path` 归一匹配，保证无论带不带 `\\?\`
/// 前缀都能取回原始注册项。
pub fn resolve_registered_root(index_dir: &Path, dir: &str) -> Result<PathBuf, String> {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return Err("目录路径不能为空".to_string());
    }
    let roots = dowse::registered_roots(index_dir).map_err(|e| e.to_string())?;
    let candidate = Path::new(trimmed);
    if let Some(exact) = roots.iter().find(|r| r.as_path() == candidate) {
        return Ok(exact.clone());
    }
    if let Some(matched) = roots
        .into_iter()
        .find(|r| dowse::same_root_path(r, candidate))
    {
        return Ok(matched);
    }
    Err(format!(
        "目录 {} 不是已注册的索引目录",
        dowse::display_path(trimmed)
    ))
}

/// 统一判断"添加文件夹"应当走首次全量引导还是增量追加：
/// - 尚未建过索引、元数据需要重建、或现有根已被全部移除为空列表时，走代际 `perform_rebuild`；
/// - 已有至少 1 个有效根时，走无损增量的 `perform_add_root`。
pub fn perform_add_or_bootstrap(app: &AppHandle, target: PathBuf) -> Result<IndexStatsDto, String> {
    perform_add_or_bootstrap_with_options(app, target, None)
}

pub fn perform_add_or_bootstrap_with_options(
    app: &AppHandle,
    target: PathBuf,
    root_opts: Option<dowse::RootOptions>,
) -> Result<IndexStatsDto, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    match dowse::inspect_index_meta(&index_dir).map_err(|e| e.to_string())? {
        dowse::IndexMetaState::Missing => {
            let canonical = target
                .canonicalize()
                .map_err(|_| "目录不存在".to_string())?;
            perform_rebuild_with_options(app, canonical, root_opts.unwrap_or_default())
        }
        dowse::IndexMetaState::NeedsRebuild => {
            let canonical = target
                .canonicalize()
                .map_err(|_| "目录不存在".to_string())?;
            let historical = dowse::recoverable_roots_from_meta(&index_dir)
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            if historical.iter().any(|r| r.is_dir()) {
                let mut healed = perform_rebuild_all_roots(app)?;
                let already_registered = dowse::registered_roots(&index_dir)
                    .unwrap_or_default()
                    .iter()
                    .any(|r| dowse::same_root_path(r, &canonical));
                if !already_registered || root_opts.is_some() {
                    let added = perform_add_root_with_options(app, canonical, root_opts)?;
                    healed.indexed += added.indexed;
                    healed.skipped += added.skipped;
                    healed.seconds += added.seconds;
                    healed.ocr_pending = added.ocr_pending;
                }
                Ok(healed)
            } else {
                perform_rebuild_with_options(app, canonical, root_opts.unwrap_or_default())
            }
        }
        dowse::IndexMetaState::Valid(roots) if roots.is_empty() => {
            let canonical = target
                .canonicalize()
                .map_err(|_| "目录不存在".to_string())?;
            perform_rebuild_with_options(app, canonical, root_opts.unwrap_or_default())
        }
        dowse::IndexMetaState::Valid(_) => perform_add_root_with_options(app, target, root_opts),
    }
}

/// 读取指定根目录的历史 `RootOptions`：优先走 `dowse::root_options_for`，若因 `schema_version`
/// 升级触发版本校验报错，则从 `<stem>-meta.json` 原始 JSON 中无损提取该根对应的策略覆盖。
pub(crate) fn recover_root_options_for(
    index_dir: &Path,
    root: &Path,
) -> Option<dowse::RootOptions> {
    if let Ok(opts) = dowse::root_options_for(index_dir, root) {
        return Some(opts);
    }
    #[derive(serde::Deserialize)]
    struct MinimalRootOptsMeta {
        #[serde(default)]
        root_options: std::collections::HashMap<String, dowse::RootOptions>,
    }
    let stem = index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index");
    let meta_path = index_dir.with_file_name(format!("{stem}-meta.json"));
    let bytes = std::fs::read(meta_path).ok()?;
    let parsed: MinimalRootOptsMeta = serde_json::from_slice(&bytes).ok()?;
    parsed
        .root_options
        .into_iter()
        .find(|(k, _)| dowse::same_root_path(Path::new(k), root))
        .map(|(_, opts)| opts)
}

/// 当索引处于 `IndexMetaState::NeedsRebuild`（如代际目录丢失损坏或 schema 跨版本升级）时，
/// 通过 `dowse::recoverable_roots_from_meta` 取回全部历史根：
/// 1. 预先快照每个根的 `RootOptions`；
/// 2. 筛选当前在线可访问的目录根；
/// 3. 用第 1 个在线根调代际全量重建建立全新索引代际；
/// 4. 依次对其余在线历史根执行 `dowse::index_root_incremental_with_options_and_progress` 无损恢复。
fn self_heal_rebuild_roots_in_dir(
    index_dir: &Path,
    mut on_progress: impl FnMut(dowse::IndexProgress),
) -> Result<(dowse::IndexStats, PathBuf), String> {
    let historical = dowse::recoverable_roots_from_meta(index_dir)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if historical.is_empty() {
        return Err("当前没有已注册的索引目录".to_string());
    }

    let online_with_opts: Vec<(PathBuf, dowse::RootOptions)> = historical
        .into_iter()
        .filter(|root| root.is_dir())
        .map(|root| {
            let opts = recover_root_options_for(index_dir, &root).unwrap_or_default();
            (root, opts)
        })
        .collect();
    if online_with_opts.is_empty() {
        return Err("已注册的索引目录当前均离线或不存在，无法重建索引".to_string());
    }

    let start = Instant::now();
    let (first_root, first_opts) = &online_with_opts[0];
    let first_stats = dowse::rebuild_index_with_options_and_progress(
        index_dir,
        first_root,
        *first_opts,
        &mut on_progress,
    )
    .map_err(|e| e.to_string())?;

    let mut total_indexed = first_stats.indexed;
    let mut total_skipped = first_stats.skipped;
    let mut total_skipped_oversize = first_stats.skipped_oversize;

    if online_with_opts.len() > 1 {
        let mut updater = dowse::IndexUpdater::open(index_dir).map_err(|e| e.to_string())?;
        for (root, opts) in &online_with_opts[1..] {
            let stats = dowse::index_root_incremental_with_options_and_progress(
                index_dir,
                root,
                Some(*opts),
                &mut updater,
                &mut on_progress,
            )
            .map_err(|e| e.to_string())?;
            total_indexed += stats.indexed;
            total_skipped += stats.skipped;
            total_skipped_oversize += stats.skipped_oversize;
        }
    }

    Ok((
        dowse::IndexStats {
            indexed: total_indexed,
            skipped: total_skipped,
            skipped_oversize: total_skipped_oversize,
            seconds: start.elapsed().as_secs_f64(),
        },
        first_root.clone(),
    ))
}

/// 重建全部已注册索引根（设置面板「保存并立即重建 / 立即重建」入口）：
/// - 若索引处于 `NeedsRebuild`（代际目录丢失损坏或 schema 升级），自动从元数据恢复全部在线历史根及其独立策略；
/// - 若当前仅有 1 个有效根，读取其既有 `RootOptions` 后走代际全量 `perform_rebuild_with_options`（绝不重置为默认态）；
/// - 若当前有 2 个及以上有效根，在同一次 `RebuildGuard` 独占期内依次对每个已注册根执行
///   `dowse::rebuild_root_with_progress`，全程复用同一个 `IndexUpdater`、推送进度事件，
///   既让最新规则对所有根完整生效，又绝不抹掉任何兄弟根目录。
pub fn perform_rebuild_all_roots(app: &AppHandle) -> Result<IndexStatsDto, String> {
    let index_dir = crate::config::index_dir().map_err(|e| e.to_string())?;
    let roots = match dowse::inspect_index_meta(&index_dir).map_err(|e| e.to_string())? {
        dowse::IndexMetaState::Missing => {
            return Err("当前没有已注册的索引目录".to_string());
        }
        dowse::IndexMetaState::NeedsRebuild => {
            app.state::<WatchController>().stop();
            app.state::<IndexingStatus>().begin_text();
            crate::tray::set_busy(app, true);
            crate::tray::refresh_tooltip(app);

            let app_for_progress = app.clone();
            let heal_res = self_heal_rebuild_roots_in_dir(&index_dir, move |progress| {
                emit_text_progress(&app_for_progress, progress);
            });
            let (stats, first_root) = match heal_res {
                Ok(pair) => pair,
                Err(err) => {
                    app.state::<IndexingStatus>().reset_idle();
                    emit_indexing_settled(app);
                    crate::tray::set_busy(app, false);
                    crate::tray::refresh_tooltip(app);
                    return Err(err);
                }
            };

            let ocr_pending = dowse::OcrQueue::for_index_dir(&index_dir).pending_len();
            let new_searcher = match dowse::Searcher::open(&index_dir) {
                Ok(searcher) => searcher,
                Err(err) => {
                    app.state::<IndexingStatus>().reset_idle();
                    emit_indexing_settled(app);
                    crate::tray::set_busy(app, false);
                    crate::tray::refresh_tooltip(app);
                    return Err(err.to_string());
                }
            };
            app.state::<SearchState>().replace(&index_dir, new_searcher);
            sync_asset_protocol_roots(app, &index_dir);
            let _ = dowse::cleanup_stale_generations(&index_dir);
            let _ = app.state::<ConfigState>().set_target_dir(first_root);

            restart_watch_after_root_op(app, &index_dir);
            app.state::<IndexingStatus>().begin_ocr(ocr_pending);
            emit_indexing_settled(app);
            crate::tray::set_busy(app, false);
            crate::tray::refresh_menu(app);
            crate::tray::refresh_tooltip(app);

            return Ok(IndexStatsDto {
                indexed: stats.indexed,
                skipped: stats.skipped,
                seconds: stats.seconds,
                ocr_pending,
                skipped_oversize: Some(stats.skipped_oversize),
            });
        }
        dowse::IndexMetaState::Valid(roots) => roots,
    };

    if roots.is_empty() {
        return Err("当前没有已注册的索引目录".to_string());
    }
    if roots.len() == 1 {
        let only_root = roots.into_iter().next().expect("checked len == 1");
        let saved_opts = dowse::root_options_for(&index_dir, &only_root).unwrap_or_default();
        return perform_rebuild_with_options(app, only_root, saved_opts);
    }

    let start = Instant::now();
    app.state::<WatchController>().stop();
    app.state::<IndexingStatus>().begin_text();
    crate::tray::set_busy(app, true);
    crate::tray::refresh_tooltip(app);

    let mut updater = match dowse::IndexUpdater::open(&index_dir) {
        Ok(updater) => updater,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };

    let mut total_indexed = 0usize;
    let mut total_skipped = 0usize;

    for root in roots {
        let app_for_progress = app.clone();
        match dowse::rebuild_root_with_progress(&index_dir, &root, &mut updater, move |progress| {
            emit_text_progress(&app_for_progress, progress);
        }) {
            Ok(stats) => {
                total_indexed += stats.indexed;
                total_skipped += stats.skipped;
            }
            Err(err) => {
                drop(updater);
                if let Ok(searcher) = dowse::Searcher::open(&index_dir) {
                    app.state::<SearchState>().replace(&index_dir, searcher);
                }
                return fail_root_op(app, &index_dir, err.to_string());
            }
        }
    }
    drop(updater);

    let ocr_pending = dowse::OcrQueue::for_index_dir(&index_dir).pending_len();

    let new_searcher = match dowse::Searcher::open(&index_dir) {
        Ok(searcher) => searcher,
        Err(err) => return fail_root_op(app, &index_dir, err.to_string()),
    };
    app.state::<SearchState>().replace(&index_dir, new_searcher);
    sync_asset_protocol_roots(app, &index_dir);

    restart_watch_after_root_op(app, &index_dir);

    app.state::<IndexingStatus>().begin_ocr(ocr_pending);
    emit_indexing_settled(app);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_menu(app);
    crate::tray::refresh_tooltip(app);

    Ok(IndexStatsDto {
        indexed: total_indexed,
        skipped: total_skipped,
        seconds: start.elapsed().as_secs_f64(),
        ocr_pending,
        skipped_oversize: None,
    })
}

/// 设置面板展示的索引存储概况：当前目录、默认目录、可用性、4 项产物占用与所在卷剩余空间。
#[derive(Serialize, Clone)]
pub struct StorageInfoDto {
    pub storage_dir: String,
    pub default_storage_dir: String,
    pub is_custom: bool,
    pub is_available: bool,
    pub total_bytes: u64,
    pub index_bytes: u64,
    pub ocr_queue_bytes: u64,
    pub available_disk_bytes: Option<u64>,
}

/// 一次存储位置迁移的返回结果（含最新存储概况与可选的旧文件清理提醒）。
#[derive(Serialize, Clone)]
pub struct MigrateStorageResultDto {
    pub info: StorageInfoDto,
    pub copied_bytes: u64,
    pub had_existing_index: bool,
    pub cleanup_warning: Option<String>,
}

/// 读取当前存储目录概况（纯只读查询，不修改任何磁盘或配置状态）。
pub fn build_storage_info(app: &AppHandle) -> Result<StorageInfoDto, String> {
    let default_dir = crate::config::default_storage_dir().map_err(|e| e.to_string())?;
    let configured = app
        .state::<ConfigState>()
        .get()
        .storage_dir
        .filter(|p| !p.as_os_str().is_empty());
    let is_custom = configured
        .as_deref()
        .is_some_and(|p| !dowse::same_root_path(p, &default_dir));
    let storage_dir = configured.unwrap_or_else(|| default_dir.clone());
    let is_available = dowse::is_storage_location_available(&storage_dir);
    let index_dir = storage_dir.join("index");
    let usage = if is_available {
        dowse::measure_storage_usage(&index_dir)
    } else {
        dowse::StorageUsage::default()
    };
    let available_disk_bytes = if is_available {
        dowse::available_disk_bytes(&storage_dir)
    } else {
        None
    };

    Ok(StorageInfoDto {
        storage_dir: dowse::display_path(&storage_dir.to_string_lossy()),
        default_storage_dir: dowse::display_path(&default_dir.to_string_lossy()),
        is_custom,
        is_available,
        total_bytes: usage.total_bytes,
        index_bytes: usage.index_bytes,
        ocr_queue_bytes: usage.ocr_queue_bytes,
        available_disk_bytes,
    })
}

/// 将索引存储位置安全迁移到新目录（`target_storage_dir == None` 表示恢复默认目录）。
///
/// 顺序不变量（Issue #71）：
/// 1. 停掉常驻监听与 OCR worker，保证无后台写入竞争；
/// 2. 调用 `dowse::migrate_storage_files` 完成 复制 → 目标只读打开校验（失败自动回滚，
///    源目录一字节不动）；
/// 3. 原子写 `config.json` 指向新存储目录；
/// 4. 驱逐旧 `OcrQueue` 单例、重载新目录 `rules.json`、替换/释放旧 `Searcher`（释放旧
///    目录上的 mmap 句柄）；
/// 5. 尽力清理旧目录文件（若外部 CLI/MCP 仍占用则返回非致命 warning）；
/// 6. 用新目录重新启动监听并刷新托盘菜单与提示。
pub fn perform_migrate_storage(
    app: &AppHandle,
    target_storage_dir: Option<PathBuf>,
) -> Result<MigrateStorageResultDto, String> {
    let default_dir = crate::config::default_storage_dir().map_err(|e| e.to_string())?;
    let old_storage_dir = crate::config::current_storage_dir().map_err(|e| e.to_string())?;
    let old_index_dir = old_storage_dir.join("index");

    let new_storage_dir = match target_storage_dir {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => default_dir.clone(),
    };
    let new_index_dir = new_storage_dir.join("index");

    app.state::<WatchController>().stop();
    crate::tray::set_busy(app, true);
    crate::tray::refresh_tooltip(app);

    let outcome = match dowse::migrate_storage_files(&old_index_dir, &new_index_dir) {
        Ok(outcome) => outcome,
        Err(err) => {
            restart_watch_after_root_op(app, &old_index_dir);
            crate::tray::set_busy(app, false);
            crate::tray::refresh_tooltip(app);
            return Err(err.to_string());
        }
    };

    let next_config_dir = if dowse::same_root_path(&new_storage_dir, &default_dir) {
        None
    } else {
        Some(new_storage_dir.clone())
    };
    if let Err(err) = app.state::<ConfigState>().set_storage_dir(next_config_dir) {
        let _ = dowse::cleanup_old_storage(&new_index_dir);
        restart_watch_after_root_op(app, &old_index_dir);
        crate::tray::set_busy(app, false);
        crate::tray::refresh_tooltip(app);
        return Err(format!("保存存储位置配置失败: {err}"));
    }

    dowse::OcrQueue::evict(&old_index_dir);
    dowse::reload_active_rules(&new_index_dir);

    if outcome.had_existing_index {
        match dowse::Searcher::open(&new_index_dir) {
            Ok(searcher) => app.state::<SearchState>().replace(&new_index_dir, searcher),
            Err(err) => {
                // 前面已经校验过可读，这里防御性回滚配置并恢复旧状态。
                let old_cfg = if dowse::same_root_path(&old_storage_dir, &default_dir) {
                    None
                } else {
                    Some(old_storage_dir.clone())
                };
                let _ = app.state::<ConfigState>().set_storage_dir(old_cfg);
                let _ = dowse::cleanup_old_storage(&new_index_dir);
                restart_watch_after_root_op(app, &old_index_dir);
                crate::tray::set_busy(app, false);
                crate::tray::refresh_tooltip(app);
                return Err(format!("切换到新索引失败: {err}"));
            }
        }
    } else {
        app.state::<SearchState>().clear();
    }

    // 此时 WatchController、OcrQueue 与旧 Searcher 都已释放，安全清理旧位置文件。
    let cleanup_warning = dowse::cleanup_old_storage(&old_index_dir);

    sync_asset_protocol_roots(app, &new_index_dir);
    restart_watch_after_root_op(app, &new_index_dir);
    sync_ocr_indexing_status(app, &new_index_dir);
    crate::tray::set_busy(app, false);
    crate::tray::refresh_menu(app);
    crate::tray::refresh_tooltip(app);

    crate::logging::log_info(
        "storage",
        &format!(
            "存储位置已迁移: {} -> {} (copied={} bytes, had_index={}, warning={})",
            dowse::display_path(&old_storage_dir.to_string_lossy()),
            dowse::display_path(&new_storage_dir.to_string_lossy()),
            outcome.copied_bytes,
            outcome.had_existing_index,
            cleanup_warning.as_deref().unwrap_or("none")
        ),
    );

    let info = build_storage_info(app)?;
    Ok(MigrateStorageResultDto {
        info,
        copied_bytes: outcome.copied_bytes,
        had_existing_index: outcome.had_existing_index,
        cleanup_warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::sync::mpsc;
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    #[test]
    fn indexing_yields_and_keeps_exclusion_until_worker_finishes() {
        let guard = RebuildGuard::new();
        let caller = std::thread::current().id();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut task = Box::pin(guard.run(move || {
            started_tx.send(std::thread::current().id()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(42)
        }));
        let first_poll = task.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let worker = started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let concurrent = tauri::async_runtime::block_on(guard.run(|| Ok(())));
        release_tx.send(()).unwrap();
        let result = tauri::async_runtime::block_on(task);

        assert!(matches!(first_poll, Poll::Pending));
        assert_ne!(caller, worker);
        assert!(concurrent.unwrap_err().contains("已有一次"));
        assert_eq!(result.unwrap(), 42);
        assert!(guard.try_begin());
        guard.end();
    }

    #[test]
    fn dropping_ipc_future_does_not_unlock_running_worker() {
        let guard = RebuildGuard::new();
        let (release_tx, release_rx) = mpsc::channel();
        let mut task = Box::pin(guard.run(move || {
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        }));
        assert!(
            task.as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        drop(task);
        let still_busy = !guard.try_begin();
        release_tx.send(()).unwrap();
        assert!(
            still_busy,
            "dropping a response must not allow overlapping writes"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while !guard.try_begin() {
            assert!(
                Instant::now() < deadline,
                "finished worker did not release permit"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        guard.end();
    }

    #[test]
    fn worker_error_and_panic_release_exclusion() {
        let guard = RebuildGuard::new();
        let error = tauri::async_runtime::block_on(guard.run(|| Err::<(), _>("test error".into())));
        assert_eq!(error.unwrap_err(), "test error");
        let panic = tauri::async_runtime::block_on(guard.run(|| -> Result<(), String> {
            panic!("injected indexing panic");
        }));
        assert!(panic.unwrap_err().contains("索引后台任务异常"));
        assert!(tauri::async_runtime::block_on(guard.run(|| Ok(()))).is_ok());
    }

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            crate::enable_fast_test_walkdir();
            use std::sync::atomic::AtomicU64;
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dowse-rebuild-guard-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rebuild_target_guard_protects_existing_roots_from_wipe() {
        let sandbox = TempDirGuard::new("wipe-guard");
        let index_dir = sandbox.0.join("index");
        let root_a = sandbox.0.join("root-a");
        let root_b = sandbox.0.join("root-b");
        std::fs::create_dir_all(&root_a).unwrap();
        std::fs::create_dir_all(&root_b).unwrap();
        std::fs::write(root_a.join("a.md"), "alpha").unwrap();
        std::fs::write(root_b.join("b.md"), "beta").unwrap();

        // 尚无索引时允许首次全量建索引。
        assert!(ensure_rebuild_target_allowed(&index_dir, &root_a).is_ok());

        dowse::rebuild_index(&index_dir, &root_a).unwrap();

        // 单根且指向同一个目录时（如设置面板"立即重建"）允许。
        let root_a_canonical = root_a.canonicalize().unwrap();
        assert!(ensure_rebuild_target_allowed(&index_dir, &root_a_canonical).is_ok());

        // 单根但换了别的目录时拒绝，防止误替换现有根。
        let err = ensure_rebuild_target_allowed(&index_dir, &root_b)
            .expect_err("指向其它目录的全量重建应被拒绝");
        assert!(err.contains("添加文件夹"));

        // 多根时即便是其中一个已有根，全量重建也会抹掉其余根，必须拒绝。
        let mut updater = dowse::IndexUpdater::open(&index_dir).unwrap();
        dowse::add_root(&index_dir, &root_b, &mut updater).unwrap();
        drop(updater);

        let multi_err = ensure_rebuild_target_allowed(&index_dir, &root_a_canonical)
            .expect_err("多根索引下全量重建应被拒绝");
        assert!(multi_err.contains("2"));

        // resolve_registered_root 既能匹配带 \\?\ 的 canonical 路径，也能匹配剥除前缀的展示路径。
        let root_b_registered = dowse::registered_roots(&index_dir)
            .unwrap()
            .into_iter()
            .nth(1)
            .unwrap();
        let root_b_display = dowse::display_path(&root_b_registered.to_string_lossy());
        assert_eq!(
            resolve_registered_root(&index_dir, &root_b_display).unwrap(),
            root_b_registered
        );
        assert!(
            resolve_registered_root(&index_dir, &sandbox.0.join("nope").to_string_lossy()).is_err()
        );
    }

    #[test]
    fn self_heal_rebuilds_multi_root_corrupted_generation_preserving_root_options() {
        let sandbox = TempDirGuard::new("self-heal-multi");
        let index_dir = sandbox.0.join("index");
        let root_a = sandbox.0.join("root-a");
        let root_b = sandbox.0.join("root-b");
        let root_offline = sandbox.0.join("root-offline");
        std::fs::create_dir_all(&root_a).unwrap();
        std::fs::create_dir_all(&root_b).unwrap();
        std::fs::create_dir_all(&root_offline).unwrap();
        std::fs::write(root_a.join("a.md"), "alpha content").unwrap();
        std::fs::write(root_b.join("b.md"), "bravo content").unwrap();
        std::fs::write(root_offline.join("c.md"), "charlie content").unwrap();

        let opts_a = dowse::RootOptions {
            respect_gitignore: Some(false),
            ocr_enabled: Some(true),
        };
        let opts_b = dowse::RootOptions {
            respect_gitignore: Some(true),
            ocr_enabled: Some(false),
        };

        dowse::rebuild_index_with_options_and_progress(&index_dir, &root_a, opts_a, |_| {})
            .unwrap();
        let mut updater = dowse::IndexUpdater::open(&index_dir).unwrap();
        dowse::index_root_incremental_with_options_and_progress(
            &index_dir,
            &root_b,
            Some(opts_b),
            &mut updater,
            |_| {},
        )
        .unwrap();
        dowse::index_root_incremental_with_options_and_progress(
            &index_dir,
            &root_offline,
            None,
            &mut updater,
            |_| {},
        )
        .unwrap();
        drop(updater);

        // 模拟其中一个根离线且当前激活代际目录损坏丢失 -> inspect_index_meta 进入 NeedsRebuild。
        std::fs::remove_dir_all(&root_offline).unwrap();
        let active_dir = dowse::active_tantivy_dir(&index_dir).unwrap();
        std::fs::remove_dir_all(&active_dir).unwrap();
        assert_eq!(
            dowse::inspect_index_meta(&index_dir).unwrap(),
            dowse::IndexMetaState::NeedsRebuild
        );
        // NeedsRebuild 下仍能提取全部历史根（供 index_status / list_indexed_roots / 托盘展示），
        // 且严禁单目录全量覆盖抹掉其它历史根（P1-02）。
        assert_eq!(effective_or_recoverable_roots(&index_dir).len(), 3);
        assert!(
            ensure_rebuild_target_allowed(&index_dir, &root_a).is_err(),
            "多根 NeedsRebuild 索引下必须拒绝单目录全量覆盖"
        );

        let (stats, _) = self_heal_rebuild_roots_in_dir(&index_dir, |_| {}).unwrap();
        assert_eq!(stats.indexed, 2);

        let recovered_roots = dowse::registered_roots(&index_dir).unwrap();
        assert_eq!(recovered_roots.len(), 2);
        assert_eq!(
            dowse::root_options_for(&index_dir, &root_a).unwrap(),
            opts_a
        );
        assert_eq!(
            dowse::root_options_for(&index_dir, &root_b).unwrap(),
            opts_b
        );

        let searcher = dowse::Searcher::open(&index_dir).unwrap();
        assert_eq!(searcher.search("alpha", 10).unwrap().len(), 1);
        assert_eq!(searcher.search("bravo", 10).unwrap().len(), 1);

        // 进一步模拟 schema_version 旧版本导致的 NeedsRebuild，验证跨版本自愈同样保留各根独立策略。
        let meta_path = sandbox.0.join("index-meta.json");
        let mut raw_meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
        raw_meta["schema_version"] = serde_json::json!(1);
        std::fs::write(&meta_path, serde_json::to_vec_pretty(&raw_meta).unwrap()).unwrap();
        assert_eq!(
            dowse::inspect_index_meta(&index_dir).unwrap(),
            dowse::IndexMetaState::NeedsRebuild
        );

        let (stats2, _) = self_heal_rebuild_roots_in_dir(&index_dir, |_| {}).unwrap();
        assert_eq!(stats2.indexed, 2);
        assert_eq!(
            dowse::root_options_for(&index_dir, &root_a).unwrap(),
            opts_a
        );
        assert_eq!(
            dowse::root_options_for(&index_dir, &root_b).unwrap(),
            opts_b
        );
    }
}
