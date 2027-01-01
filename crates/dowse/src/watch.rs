//! 实时文件监听主循环。[`EventSource`] 是事件源抽象（当前实现
//! [`NotifyEventSource`]，基于 notify 库），[`run_watch`] 消费事件源产出的
//! [`crate::WatchEvent`]，经防抖队列合并后批量提交给 `IndexUpdater`。
//! [`watch_roots_auto`] 是给宿主用的高层入口：按每个根的卷能力自动选事件源
//! （NTFS 快车道或 notify 慢车道），并在内部起对账线程追平启动前的变化。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use notify::event::{ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, RecursiveMode, Watcher};

use crate::drives::{RootMove, matches_any_root};
use crate::events::{Debouncer, QUIET_WINDOW_MS, WatchEvent};
use crate::indexer::IndexProgress;
use crate::updater::{ApplyResult, BatchOutcome, IndexUpdater};

/// 检查各根目录是否断开、重新上线的默认间隔（15 秒）。
const DEFAULT_OFFLINE_PROBE_INTERVAL: Duration = Duration::from_secs(15);

/// 单轮 `flush_batch` 前后非阻塞排干 `mpsc` 积压事件的有界上限，避免重 I/O 期间重复原始事件无限堆积。
const MAX_CHANNEL_DRAIN_BATCH: usize = 10_000;

/// 满水位或非瞬态提交错误退回防抖队列时的指数退避阶梯（毫秒：250ms -> 500ms -> 1s -> 2s -> 上限 5s）。
const RETRY_BACKOFF_STEPS_MS: [u64; 5] = [250, 500, 1_000, 2_000, 5_000];

fn retry_backoff_duration(consecutive_failures: u32) -> Duration {
    if consecutive_failures == 0 {
        return Duration::ZERO;
    }
    let idx = ((consecutive_failures - 1) as usize).min(RETRY_BACKOFF_STEPS_MS.len() - 1);
    Duration::from_millis(RETRY_BACKOFF_STEPS_MS[idx])
}

/// 文件系统事件源抽象。里程碑 3 用 notify 做第一个实现；里程碑 6 的 NTFS
/// USN Journal 快速路径只要再实现这个 trait，就能接进同一条"防抖 → 更新"流水线，
/// 上层的 run_watch 完全不用改。
pub trait EventSource {
    /// 开始监听给定的根目录，把归一后的 WatchEvent 源源不断塞进 tx。
    /// 返回一个 guard——drop 掉它就停止监听（notify 的 watcher 正是这个语义）。
    fn watch(&self, roots: &[PathBuf], tx: Sender<WatchEvent>) -> Result<Box<dyn WatchGuard>>;
}

/// 监听句柄：留住它监听就继续，drop 掉就停。
pub trait WatchGuard: Send {
    /// 是否需要定期检查根目录的在线状态。返回 `false` 时下面几个方法都不会被调用。
    fn has_offline_roots(&self) -> bool {
        false
    }

    /// 告知索引目录，用来核对各根目录是不是原来那个盘。监听循环开始时调用一次。
    fn set_index_dir(&mut self, _index_dir: &Path) {}

    /// 摘掉已经断开（或者换成了别的盘）的根目录，返回当前全部离线的根目录。
    fn detach_offline_roots(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// 某个离线根目录的盘以新盘符回来了，之后按新路径监听。
    fn root_moved(&mut self, _moved: &RootMove) {}

    /// 探测离线的根目录是否已恢复在线；对已恢复可达的目录挂载监听并返回其路径列表，
    /// 供主监听循环紧接着持锁补跑 `reconcile` 并触发提交回调。
    fn poll_offline_roots(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }
}

/// 基于 notify 库的跨平台事件源。把各平台原生事件翻译成 WatchEvent。
pub struct NotifyEventSource;

impl NotifyEventSource {
    /// 以自定义离线根目录探测周期运行 `NotifyEventSource` 监听主循环。
    ///
    /// 默认 [`run_watch`] 的探测间隔为 15 秒；测试可传入更短间隔（如 `50ms`）在毫秒级验证移动盘/网络盘重连热补挂与补账。
    pub fn run_with_probe_interval(
        roots: &[PathBuf],
        updater: Arc<Mutex<IndexUpdater>>,
        stop: Arc<AtomicBool>,
        offline_probe_interval: Duration,
        on_progress: impl FnMut(WatchProgress),
    ) -> Result<()> {
        run_watch_with_probe_interval(
            NotifyEventSource,
            roots,
            updater,
            stop,
            offline_probe_interval,
            on_progress,
        )
    }

    fn watch_with_policy(
        &self,
        roots: &[PathBuf],
        tx: Sender<WatchEvent>,
        allow_all_initially_offline: bool,
    ) -> Result<Box<dyn WatchGuard>> {
        let lost = Arc::new(Mutex::new(Vec::new()));
        let lost_in_callback = lost.clone();
        let tracked_roots = Arc::new(Mutex::new(roots.to_vec()));
        let roots_in_callback = tracked_roots.clone();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let paths = match &res {
                Ok(event) if matches!(event.kind, EventKind::Remove(_)) => &event.paths[..],
                Err(err) => &err.paths[..],
                _ => &[],
            };
            // 根目录本身被删或读取出错之后，notify 就不再监听它了。拔盘后很快又插回来
            // 时，定期检查看不出断开过，全靠这里记下来。
            record_lost_root_paths(paths, &roots_in_callback, &lost_in_callback);
            match res {
                Ok(event) => translate_event(&event, &tx),
                // 单个监听错误（某个子目录权限变化等）不该掀翻整条流水线，记日志继续。
                Err(err) => crate::diag::log_warn("watch", tr!("文件监听回调出错: {err}")),
            }
        })
        .context(crate::i18n::tr_str("创建文件监听器失败"))?;

        let mut watched_roots = Vec::new();
        let mut offline_roots = Vec::new();
        let mut first_err: Option<anyhow::Error> = None;
        for root in roots {
            let watch_res = if !crate::reconcile::is_root_accessible(root) {
                Err(
                    anyhow::anyhow!(crate::i18n::tr_str("目录当前离线或不可访问"))
                        .context(tr!("监听目录失败: {}", root.display())),
                )
            } else {
                watcher
                    .watch(root, RecursiveMode::Recursive)
                    .with_context(|| tr!("监听目录失败: {}", root.display()))
            };
            match watch_res {
                Ok(()) => watched_roots.push(root.clone()),
                Err(err) => {
                    crate::diag::log_warn(
                        "watch",
                        tr!(
                            "跳过无法监听的根目录（待上线后自动热补挂）{}: {err:#}",
                            crate::display_path(&root.to_string_lossy())
                        ),
                    );
                    offline_roots.push(root.clone());
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if !allow_all_initially_offline && !roots.is_empty() && watched_roots.is_empty() {
            return Err(first_err.expect("no watched root implies at least one error"));
        }

        Ok(Box::new(NotifyGuard {
            watcher,
            index_dir: None,
            watched_roots,
            offline_roots,
            tracked_roots,
            lost,
        }))
    }
}

impl EventSource for NotifyEventSource {
    fn watch(&self, roots: &[PathBuf], tx: Sender<WatchEvent>) -> Result<Box<dyn WatchGuard>> {
        self.watch_with_policy(roots, tx, false)
    }
}

fn record_lost_root_paths(
    paths: &[PathBuf],
    tracked_roots: &Mutex<Vec<PathBuf>>,
    lost: &Mutex<Vec<PathBuf>>,
) {
    let is_tracked_root = !paths.is_empty() && {
        let tracked = tracked_roots.lock().unwrap_or_else(|e| e.into_inner());
        paths.iter().any(|path| matches_any_root(path, &tracked))
    };
    if is_tracked_root {
        lost.lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(paths);
    }
}

fn replace_root_path(roots: &mut [PathBuf], moved: &RootMove) {
    for root in roots {
        if crate::meta::same_root_path(root, &moved.from) {
            root.clone_from(&moved.to);
        }
    }
}

/// 持有 notify watcher 与各根目录的在线状态；drop 时 watcher 一起 drop，监听自动停止。
struct NotifyGuard {
    watcher: notify::RecommendedWatcher,
    index_dir: Option<PathBuf>,
    watched_roots: Vec<PathBuf>,
    offline_roots: Vec<PathBuf>,
    /// 供 notify 回调识别根目录路径，随盘符变化同步更新。
    tracked_roots: Arc<Mutex<Vec<PathBuf>>>,
    /// notify 报告已经失效的监听路径，由回调线程写入。
    lost: Arc<Mutex<Vec<PathBuf>>>,
}

impl NotifyGuard {
    fn unreachable_roots(&self) -> Vec<PathBuf> {
        self.index_dir
            .as_deref()
            .map(crate::drives::unreachable_roots)
            .unwrap_or_default()
    }
}

impl WatchGuard for NotifyGuard {
    fn has_offline_roots(&self) -> bool {
        // 在线的盘随时可能被拔掉，所以只要有根就要定期检查。
        !self.watched_roots.is_empty() || !self.offline_roots.is_empty()
    }

    fn set_index_dir(&mut self, index_dir: &Path) {
        self.index_dir = Some(index_dir.to_path_buf());
        self.detach_offline_roots();
    }

    fn detach_offline_roots(&mut self) -> Vec<PathBuf> {
        let mut gone = std::mem::take(&mut *self.lost.lock().unwrap_or_else(|e| e.into_inner()));
        gone.extend(self.unreachable_roots());
        for root in self
            .watched_roots
            .extract_if(.., |root| matches_any_root(root, &gone))
        {
            // 已经失效的监听会返回"找不到"，不要紧。
            let _ = self.watcher.unwatch(&root);
            crate::diag::log_info(
                "watch",
                tr!(
                    "根目录已断开，索引保留，恢复后自动继续: {}",
                    crate::display_path(&root.to_string_lossy())
                ),
            );
            self.offline_roots.push(root);
        }
        self.offline_roots.clone()
    }

    fn root_moved(&mut self, moved: &RootMove) {
        replace_root_path(&mut self.offline_roots, moved);
        let mut tracked = self.tracked_roots.lock().unwrap_or_else(|e| e.into_inner());
        replace_root_path(&mut tracked, moved);
    }

    fn poll_offline_roots(&mut self) -> Vec<PathBuf> {
        if self.offline_roots.is_empty() {
            return Vec::new();
        }
        let unreachable = self.unreachable_roots();
        let mut recovered = Vec::new();
        let mut remaining = Vec::with_capacity(self.offline_roots.len());
        for root in self.offline_roots.drain(..) {
            if !matches_any_root(&root, &unreachable) && crate::reconcile::is_root_accessible(&root)
            {
                match self.watcher.watch(&root, RecursiveMode::Recursive) {
                    Ok(()) => {
                        crate::diag::log_info(
                            "watch",
                            tr!(
                                "离线根目录已恢复在线并热补挂监听: {}",
                                crate::display_path(&root.to_string_lossy())
                            ),
                        );
                        self.watched_roots.push(root.clone());
                        recovered.push(root);
                    }
                    Err(err) => {
                        crate::diag::log_warn(
                            "watch",
                            tr!(
                                "离线根目录探测恢复但挂载监听暂未成功，稍后重试 {}: {err:#}",
                                crate::display_path(&root.to_string_lossy())
                            ),
                        );
                        remaining.push(root);
                    }
                }
            } else {
                remaining.push(root);
            }
        }
        self.offline_roots = remaining;
        recovered
    }
}

/// 把一条 notify 事件翻译成若干 WatchEvent 发进队列。
/// 这里做文件系统 IO（判断路径是文件还是目录、目录整体移入时展开子文件），
/// 属于事件源适配层；纯粹的防抖/合并逻辑在 events.rs 里，不碰 IO。
fn translate_event(event: &Event, tx: &Sender<WatchEvent>) {
    match &event.kind {
        EventKind::Create(_) => {
            for p in &event.paths {
                emit_upsert(p, tx);
            }
        }
        EventKind::Modify(ModifyKind::Name(mode)) => {
            translate_rename(*mode, &event.paths, tx);
        }
        // 内容/元数据修改：当作 upsert（先删后加）。
        EventKind::Modify(_) => {
            for p in &event.paths {
                emit_upsert(p, tx);
            }
        }
        EventKind::Remove(kind) => {
            for p in &event.paths {
                emit_remove(*kind, p, tx);
            }
        }
        // Any 是 notify 的"不精确"兜底：尽力而为——还在就当改，没了就当删。
        EventKind::Any => {
            for p in &event.paths {
                emit_best_effort(p, tx);
            }
        }
        // Access（打开/关闭/执行）与索引无关；Other 是无法表达的已知类型，
        // 两者都没有可靠的语义，忽略。
        EventKind::Access(_) | EventKind::Other => {}
    }
}

/// 一个路径的新增/修改：目录就发一个 UpsertDir 标记，文件就直接 upsert。
/// 目录整体被移入或复制进监听范围时，notify 只报一个目录事件，得自己下钻——
/// 但下钻的完整 walk **不能**在这里做：这里是 notify 的回调线程，大目录的
/// walk 阻塞到秒级会让 OS 的目录变更缓冲（Windows 上是 ReadDirectoryChangesW
/// 的内核缓冲区，容量有限）来不及被消费而溢出丢事件。真正的展开挪到消费侧
/// 线程（`IndexUpdater::apply` 处理 `PendingOp::UpsertTree` 时）去做。
fn emit_upsert(path: &Path, tx: &Sender<WatchEvent>) {
    if crate::cloud::is_symlink_path(path) {
        return;
    }
    if crate::cloud::is_dir_no_follow(path) {
        let _ = tx.send(WatchEvent::UpsertDir(path.to_path_buf()));
    } else {
        // 文件已不在（建了又秒删）也照发 Upsert：更新器会先删后发现无内容可加，
        // 等价于一次删除，幂等无害。
        let _ = tx.send(WatchEvent::Upsert(path.to_path_buf()));
    }
}

/// 一个路径的删除。notify 能分清文件/目录时精确处理；分不清（Any/Other，路径已删
/// 没法 stat）就发一条 RemoveDir——它在更新器里是"删这个 path 本身 + 前缀圈选删子树"，
/// 文件和目录两种情形一并覆盖。**不能**再补发一条精确 Remove：同一 path 的两条事件
/// 会在防抖队列里按 path 合并、后者覆盖前者，反而漏删。
fn emit_remove(kind: RemoveKind, path: &Path, tx: &Sender<WatchEvent>) {
    match kind {
        RemoveKind::File => {
            let _ = tx.send(WatchEvent::Remove(path.to_path_buf()));
        }
        // Folder / Any / Other 一律走 RemoveDir（= 删自身 + 删子树），一条搞定。
        _ => {
            let _ = tx.send(WatchEvent::RemoveDir(path.to_path_buf()));
        }
    }
}

/// 重命名的翻译。Both 一次给出 from/to；From/To 分两次给。
fn translate_rename(mode: RenameMode, paths: &[PathBuf], tx: &Sender<WatchEvent>) {
    match mode {
        RenameMode::Both if paths.len() == 2 => {
            let (from, to) = (&paths[0], &paths[1]);
            if crate::cloud::is_symlink_path(to) {
                // 目标为符号链接或目录联接点：只清理旧路径，拒绝把软链/联接点入队。
                let _ = tx.send(WatchEvent::RemoveDir(from.to_path_buf()));
            } else if crate::cloud::is_dir_no_follow(to) {
                // 目录改名：旧路径整棵前缀删，新路径下钻重新收录。
                let _ = tx.send(WatchEvent::RemoveDir(from.to_path_buf()));
                emit_upsert(to, tx);
            } else {
                let _ = tx.send(WatchEvent::Rename {
                    from: from.to_path_buf(),
                    to: to.to_path_buf(),
                });
            }
        }
        // 只有旧名（移出监听范围/改名的前半）：当删除。文件/目录分不清，发一条
        // RemoveDir（删自身 + 删子树）即可，别再补 Remove（同 path 会被合并覆盖）。
        RenameMode::From => {
            for p in paths {
                let _ = tx.send(WatchEvent::RemoveDir(p.to_path_buf()));
            }
        }
        // 只有新名（移入监听范围/改名的后半）：当新增。
        RenameMode::To => {
            for p in paths {
                emit_upsert(p, tx);
            }
        }
        // Both 但路径数不是 2，或 Any/Other：尽力而为。
        _ => {
            if paths.len() == 2 {
                translate_rename(RenameMode::Both, paths, tx);
            } else {
                for p in paths {
                    emit_best_effort(p, tx);
                }
            }
        }
    }
}

/// 分不清事件类型时的兜底：路径还在就当 upsert，没了就当删除（文件+子树都删）。
fn emit_best_effort(path: &Path, tx: &Sender<WatchEvent>) {
    if crate::cloud::path_exists_no_follow(path) {
        emit_upsert(path, tx);
    } else {
        // 一条 RemoveDir 覆盖文件+目录两种情形（见 emit_remove 的说明）。
        let _ = tx.send(WatchEvent::RemoveDir(path.to_path_buf()));
    }
}

/// 监听循环对外汇报的进度，给 CLI 打日志、给托盘端刷新状态用。
#[derive(Debug, Clone)]
pub enum WatchProgress {
    /// 收到一个原始事件（防抖前）。
    Received(WatchEvent),
    /// 一批防抖后的变更已提交入索引。
    Committed {
        /// 这一批提交里防抖合并后的变更条数。
        batch_size: usize,
        /// 这一批落进索引后的收录/删除/跳过明细。
        outcome: BatchOutcome,
    },
    /// 提交失败，这批已退回队列、下个窗口重试。
    CommitFailed(String),
    /// 某个根目录的盘换了盘符，索引里的路径已经改好。
    RootMoved(RootMove),
    /// 正在同步一个目录：先扫描（总数未知），再写入差异。
    Syncing {
        /// 正在同步的索引根。
        root: PathBuf,
        /// 当前阶段和计数。
        progress: IndexProgress,
    },
    /// 这个目录的同步结束了，不论成功、失败还是被中断。
    SyncEnded {
        /// 同步结束的索引根。
        root: PathBuf,
    },
}

/// 监听主循环：把事件源 → 防抖队列 → 增量更新器串起来，阻塞运行直到 stop 置位。
///
/// - 500ms 静默窗口由 `recv_timeout` 驱动：每来一个事件就重置等待，静默满 500ms
///   才刷一批；事件持续不断时靠水位（5000）强制刷批，不会无限攒着。
/// - 一批一次 commit（commit 是重操作）。提交失败就把这批退回队列下轮重试。
/// - stop 每个窗口 tick（≤500ms）检查一次，所以 Ctrl+C / 退出能及时生效。
///
/// updater 用 `Arc<Mutex<_>>` 传入，好和启动对账共用同一个 writer；搜索侧是独立
/// reader，监听运行时索引照常可搜。
pub fn run_watch(
    source: impl EventSource,
    roots: &[PathBuf],
    updater: Arc<Mutex<IndexUpdater>>,
    stop: Arc<AtomicBool>,
    on_progress: impl FnMut(WatchProgress),
) -> Result<()> {
    run_watch_with_probe_interval(
        source,
        roots,
        updater,
        stop,
        DEFAULT_OFFLINE_PROBE_INTERVAL,
        on_progress,
    )
}

pub(crate) fn run_watch_with_probe_interval(
    source: impl EventSource,
    roots: &[PathBuf],
    updater: Arc<Mutex<IndexUpdater>>,
    stop: Arc<AtomicBool>,
    offline_probe_interval: Duration,
    on_progress: impl FnMut(WatchProgress),
) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel::<WatchEvent>();
    let guard = source.watch(roots, tx)?;
    run_watch_loop_with_guard(
        guard,
        rx,
        roots,
        updater,
        stop,
        offline_probe_interval,
        on_progress,
    )
}

fn run_watch_loop_with_guard(
    mut guard: Box<dyn WatchGuard>,
    rx: Receiver<WatchEvent>,
    roots: &[PathBuf],
    updater: Arc<Mutex<IndexUpdater>>,
    stop: Arc<AtomicBool>,
    offline_probe_interval: Duration,
    mut on_progress: impl FnMut(WatchProgress),
) -> Result<()> {
    let index_dir = updater
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .index_dir()
        .to_path_buf();
    guard.set_index_dir(&index_dir);
    let mut debouncer = Debouncer::new(roots.to_vec()).ignoring_storage_of(&index_dir);
    let window = Duration::from_millis(QUIET_WINDOW_MS);
    let probe_interval = offline_probe_interval.max(Duration::from_millis(1));
    let mut last_event_at: Option<Instant> = None;
    let mut last_offline_probe = Instant::now();
    let mut consecutive_failures = 0u32;
    let mut next_retry_at: Option<Instant> = None;

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let flush_deadline = if debouncer.is_empty() {
            None
        } else {
            let quiet_at = last_event_at.map(|t| t + window).unwrap_or(now);
            Some(match next_retry_at {
                Some(retry_at) => quiet_at.max(retry_at),
                None => quiet_at,
            })
        };

        let mut wait = match flush_deadline {
            Some(deadline) => deadline.saturating_duration_since(now),
            None => window,
        };
        if guard.has_offline_roots() {
            let next_probe_at = last_offline_probe + probe_interval;
            wait = wait.min(next_probe_at.saturating_duration_since(now));
        }

        let mut disconnected = false;
        match rx.recv_timeout(wait) {
            Ok(event) => {
                // OCR 期间索引自己的文件改个不停，不能让它们一直推迟真正的变更。
                if !debouncer.is_own_change(&event) {
                    last_event_at = Some(Instant::now());
                }
                on_progress(WatchProgress::Received(event.clone()));
                let reached_water = debouncer.push(event);
                // 水位到了且不在失败退避冷却期内，立刻排干积压并刷批
                let in_backoff = next_retry_at.is_some_and(|t| Instant::now() < t);
                if reached_water && !in_backoff {
                    let (_, ch_closed) =
                        drain_pending_channel(&rx, &mut debouncer, &mut on_progress);
                    disconnected = ch_closed;
                    flush_batch_with_backoff(
                        &mut debouncer,
                        &updater,
                        Some(&stop),
                        &mut consecutive_failures,
                        &mut next_retry_at,
                        &mut on_progress,
                    );
                    if !stop.load(Ordering::Relaxed) {
                        let (drained_after, ch_closed_after) =
                            drain_pending_channel(&rx, &mut debouncer, &mut on_progress);
                        if drained_after > 0 {
                            last_event_at = Some(Instant::now());
                        }
                        disconnected |= ch_closed_after;
                    }
                    if debouncer.is_empty() {
                        last_event_at = None;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let should_flush =
                    !debouncer.is_empty() && flush_deadline.is_none_or(|d| Instant::now() >= d);
                if should_flush {
                    let (_, ch_closed) =
                        drain_pending_channel(&rx, &mut debouncer, &mut on_progress);
                    disconnected = ch_closed;
                    flush_batch_with_backoff(
                        &mut debouncer,
                        &updater,
                        Some(&stop),
                        &mut consecutive_failures,
                        &mut next_retry_at,
                        &mut on_progress,
                    );
                    if !stop.load(Ordering::Relaxed) {
                        let (drained_after, ch_closed_after) =
                            drain_pending_channel(&rx, &mut debouncer, &mut on_progress);
                        if drained_after > 0 {
                            last_event_at = Some(Instant::now());
                        }
                        disconnected |= ch_closed_after;
                    }
                    if debouncer.is_empty() {
                        last_event_at = None;
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if !stop.load(Ordering::Relaxed)
            && guard.has_offline_roots()
            && last_offline_probe.elapsed() >= probe_interval
        {
            last_offline_probe = Instant::now();
            let offline = guard.detach_offline_roots();
            if !offline.is_empty() {
                let moved = {
                    let mut up_guard = updater.lock().unwrap_or_else(|e| e.into_inner());
                    crate::drives::follow(&mut up_guard, Some(&offline))
                };
                match moved {
                    Ok(moves) => {
                        for m in moves {
                            guard.root_moved(&m);
                            debouncer.root_moved(&m);
                            on_progress(WatchProgress::RootMoved(m));
                        }
                    }
                    Err(err) => log_move_failure(&err),
                }
            }
            for recovered_root in guard.poll_offline_roots() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let rec_res = crate::reconcile::reconcile_shared(
                    &recovered_root,
                    &updater,
                    &stop,
                    &mut on_progress,
                );
                match rec_res {
                    Ok(None) => break,
                    Ok(Some(stats)) => {
                        on_progress(WatchProgress::Committed {
                            batch_size: stats.added + stats.modified + stats.removed,
                            outcome: BatchOutcome {
                                upserted: stats.added + stats.modified,
                                removed: stats.removed,
                                skipped: 0,
                            },
                        });
                    }
                    Err(err) => {
                        crate::diag::log_warn(
                            "watch",
                            tr!(
                                "热补挂根目录对账失败 {}: {err:#}",
                                crate::display_path(&recovered_root.to_string_lossy())
                            ),
                        );
                        on_progress(WatchProgress::CommitFailed(err.to_string()));
                    }
                }
            }
        }

        if disconnected {
            break;
        }
    }

    // 退出前：若非因持续提交失败处于退避期，把残留变更刷掉（传入 stop，避免取消中的超大 UpsertTree 阻塞退出）。
    if !debouncer.is_empty() && next_retry_at.is_none() {
        flush_batch_with_backoff(
            &mut debouncer,
            &updater,
            Some(&stop),
            &mut consecutive_failures,
            &mut next_retry_at,
            &mut on_progress,
        );
    }
    Ok(())
}

/// 非阻塞排干通道中积压的原始事件并入防抖队列去重（单轮上限 `MAX_CHANNEL_DRAIN_BATCH` 条）。
/// 每消费一条都照常触发 `WatchProgress::Received`，确保快车道 `CursorSync` FIFO 游标严格对齐。
/// 返回 `(排干条数, 通道是否已断开)`。
fn drain_pending_channel(
    rx: &Receiver<WatchEvent>,
    debouncer: &mut Debouncer,
    on_progress: &mut dyn FnMut(WatchProgress),
) -> (usize, bool) {
    let mut count = 0usize;
    for _ in 0..MAX_CHANNEL_DRAIN_BATCH {
        match rx.try_recv() {
            Ok(ev) => {
                count += 1;
                on_progress(WatchProgress::Received(ev.clone()));
                let _ = debouncer.push(ev);
            }
            Err(TryRecvError::Empty) => return (count, false),
            Err(TryRecvError::Disconnected) => return (count, true),
        }
    }
    (count, false)
}

/// 排干防抖队列、提交一批。空批直接返回。
/// - 提交成功：清零连续失败计数与退避时间戳；
/// - 提交被 `stop` 取消：直接返回，不触发错误回调；
/// - 提交失败：把本批退回队列，递增 `consecutive_failures` 并按指数退避设置 `next_retry_at`。
fn flush_batch_with_backoff(
    debouncer: &mut Debouncer,
    updater: &Mutex<IndexUpdater>,
    cancel: Option<&AtomicBool>,
    consecutive_failures: &mut u32,
    next_retry_at: &mut Option<Instant>,
    on_progress: &mut dyn FnMut(WatchProgress),
) {
    if debouncer.is_empty() {
        return;
    }
    let batch = debouncer.drain();
    let batch_size = batch.len();

    let apply_res = {
        let mut guard = updater.lock().unwrap_or_else(|e| e.into_inner());
        guard.apply_cancelable(&batch, cancel)
    };
    match apply_res {
        Ok(ApplyResult::Committed(outcome)) => {
            *consecutive_failures = 0;
            *next_retry_at = None;
            on_progress(WatchProgress::Committed {
                batch_size,
                outcome,
            });
        }
        Ok(ApplyResult::Cancelled) => {}
        Err(err) => {
            // 本批退回队列，进入指数退避窗口；期间新来的同 path 事件优先合并。
            debouncer.requeue(batch);
            *consecutive_failures = consecutive_failures.saturating_add(1);
            *next_retry_at = Some(Instant::now() + retry_backoff_duration(*consecutive_failures));
            on_progress(WatchProgress::CommitFailed(err.to_string()));
        }
    }
}

fn log_move_failure(err: &anyhow::Error) {
    crate::diag::log_warn("watch", tr!("更新盘符失败，稍后重试: {err:#}"));
}

/// 按卷判定自动选监听路径的入口（里程碑 6）：每个根探测 NTFS + 管理员权限，
/// 拿得到就走 MFT/USN 快车道，拿不到就走现有的 walkdir + notify 慢车道
/// （设计文档第一节）。CLI 的 `dowse watch` 和托盘常驻程序的监听线程都应该
/// 调这个函数替代直接调 `run_watch(NotifyEventSource, ...)`——这是"上层
/// 完全不用感知快慢车道差别"在代码上的落地：调用方只需要把原来的
/// `run_watch(NotifyEventSource, &roots, ...)` 换成
/// `watch_roots_auto(index_dir, &roots, ...)`，其余逻辑不用动。
///
/// 一台机器可能同时有走得快的盘和走不了快车道的盘（比如 C 盘有管理员权限、
/// U 盘是 FAT32），两条车道会分别起监听、共用同一个 `updater`/`stop`。
/// 只有慢车道（最常见：非管理员运行）时完全复用里程碑 3 的老路径，
/// 不引入任何新线程/新开销。
///
/// `on_progress` 要求 `Fn`（不是 `FnMut`）+ `Send + Sync`：混合车道场景下
/// 快慢两条车道各自在自己的线程里调用它，需要能从多个线程并发调用。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::{Path, PathBuf};
/// use std::sync::atomic::AtomicBool;
/// use std::sync::{Arc, Mutex};
/// use dowse::{IndexUpdater, WatchProgress, watch_roots_auto};
///
/// let index_dir = Path::new("./my-index");
/// let roots = vec![PathBuf::from("./my-documents")];
///
/// // 监听循环和启动对账共用同一个写入端。
/// let updater = Arc::new(Mutex::new(IndexUpdater::open(index_dir)?));
/// // 从别的线程（比如 Ctrl+C 处理）把它置成 true，就让监听收尾退出。
/// let stop = Arc::new(AtomicBool::new(false));
///
/// // 阻塞运行直到 stop 置位；每收到事件 / 每提交一批都会回调一次。
/// watch_roots_auto(index_dir, &roots, updater, stop, |progress: WatchProgress| {
///     println!("{progress:?}");
/// })?;
/// # Ok(())
/// # }
/// ```
pub fn watch_roots_auto(
    index_dir: &Path,
    roots: &[PathBuf],
    updater: Arc<Mutex<IndexUpdater>>,
    stop: Arc<AtomicBool>,
    on_progress: impl Fn(WatchProgress) + Send + Sync + 'static,
) -> Result<()> {
    // 清理上次全量重建异常中断残留的暂存代际或旧代际目录（Issue #52）。
    crate::meta::cleanup_stale_generations(index_dir);

    // 先跟上盘符变化，再清理孤儿：否则改到一半的文档会被当成孤儿删掉。
    let mut roots = roots.to_vec();
    let moved = {
        let mut guard = updater.lock().unwrap_or_else(|e| e.into_inner());
        crate::drives::follow_moved_drives(&mut guard)
    };
    match moved {
        Ok(moves) => {
            for m in moves {
                if let Some(root) = roots
                    .iter_mut()
                    .find(|root| crate::meta::same_root_path(root, &m.from))
                {
                    root.clone_from(&m.to);
                }
                on_progress(WatchProgress::RootMoved(m));
            }
        }
        Err(err) => log_move_failure(&err),
    }
    let roots = &roots[..];

    // 孤儿文档清理（多根索引，里程碑 7 + RED-WATCH-02）：
    // 调用方可能只传入局部单目录切片（如 `dowse watch D:\repo-a`），必须先把 `meta.json`
    // 中全局已注册根目录与传入 `roots` 取并集（`protected_roots = registered ∪ roots`），
    // 再交给 `reconcile_orphans`；若读取 `meta.json` 遇到文件锁/I/O 错误则跳过本次孤儿清理，
    // 绝不把全局其余已注册根误判为孤儿抹除。
    match crate::meta::recoverable_roots_from_meta(index_dir) {
        Ok(registered_opt) => {
            let mut protected_roots = registered_opt.unwrap_or_default();
            for r in roots {
                if !protected_roots
                    .iter()
                    .any(|existing| crate::meta::same_root_path(existing, r))
                {
                    protected_roots.push(r.clone());
                }
            }
            let mut guard = updater.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(err) = crate::reconcile::reconcile_orphans(&protected_roots, &mut guard) {
                crate::diag::log_warn("watch", tr!("孤儿文档清理失败: {err:#}"));
            }
        }
        Err(err) => {
            crate::diag::log_warn(
                "watch",
                tr!("读取已注册根目录列表失败，跳过本次孤儿文档清理以保护存量索引: {err:#}"),
            );
        }
    }

    let unreachable = crate::drives::unreachable_roots(index_dir);
    let mut fast_roots = Vec::new();
    let mut slow_roots = Vec::new();
    for root in roots {
        if crate::drives::matches_any_root(root, &unreachable)
            || !crate::reconcile::is_root_accessible(root)
        {
            // 启动时离线/被删的根目录直接归入慢车道，交由 NotifyGuard::offline_roots 定期探测并在重新挂载后热补挂对账，
            // 同时避免单个离线目录拖垮同卷健康根的 MFT/USN 快车道初始化。
            slow_roots.push(root.clone());
            continue;
        }
        match crate::volume::probe_root_capability(root) {
            crate::volume::RootCapability::Fast { .. } => fast_roots.push(root.clone()),
            crate::volume::RootCapability::Fallback { .. } => slow_roots.push(root.clone()),
        }
    }

    #[cfg(windows)]
    let volume_starts = if fast_roots.is_empty() {
        None
    } else {
        match crate::usn::bootstrap_fast_roots(index_dir, &fast_roots, &updater, &stop, &mut |p| {
            on_progress(p)
        }) {
            Ok(starts) => {
                // 游标有效时不经过对账，在这里给旧索引补上卷标识。
                if let Err(err) = crate::meta::remember_volumes(index_dir, &fast_roots) {
                    crate::diag::log_warn("watch", format!("{err:#}"));
                }
                Some(starts)
            }
            Err(err) => {
                // 诚实降级不只是"探测阶段没权限就走慢车道"：真正 bootstrap
                // 时才暴露的问题（比如探测和 bootstrap 之间权限被收回）
                // 也不该让整个监听起不来——把这些根并入慢车道，这次运行
                // 整体退回 walkdir + notify，下次启动再重新探测。
                crate::diag::log_warn(
                    "watch",
                    tr!("快速路径初始化失败，本次运行整体退回 walkdir + notify: {err:#}"),
                );
                slow_roots.append(&mut fast_roots);
                None
            }
        }
    };
    #[cfg(not(windows))]
    let volume_starts: Option<()> = None;

    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }

    if fast_roots.is_empty() || volume_starts.is_none() {
        for root in &slow_roots {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if let Err(err) =
                crate::reconcile::reconcile_shared(root, &updater, &stop, &mut |p| on_progress(p))
            {
                crate::diag::log_warn(
                    "watch",
                    tr!(
                        "启动对账 {} 失败: {err:#}",
                        crate::display_path(&root.to_string_lossy())
                    ),
                );
            }
        }
        // 全部离线也照样驻留，等盘插上。
        let (tx, rx) = std::sync::mpsc::channel::<WatchEvent>();
        let guard = NotifyEventSource.watch_with_policy(&slow_roots, tx, true)?;
        return run_watch_loop_with_guard(
            guard,
            rx,
            &slow_roots,
            updater,
            stop,
            DEFAULT_OFFLINE_PROBE_INTERVAL,
            on_progress,
        );
    }

    // 非 Windows 平台上 volume_starts 恒为 None（见上面的 #[cfg(not(windows))]
    // 分支），所以上面这个 if 恒真，一定会在到达这里之前 return——这条
    // unreachable! 纯粹是给编译器一个 `Result<()>` 类型的桩，让函数在非
    // Windows 平台上也能完成类型检查，不代表这条路径真的会被执行到。
    #[cfg(not(windows))]
    unreachable!("非 Windows 平台上面的 if 恒真，已在此之前 return");

    #[cfg(windows)]
    {
        let on_progress: Arc<dyn Fn(WatchProgress) + Send + Sync> = Arc::new(on_progress);
        let slow_handle = if slow_roots.is_empty() {
            None
        } else {
            let slow_roots = slow_roots.clone();
            let updater = updater.clone();
            let stop = stop.clone();
            let on_progress = on_progress.clone();
            Some(std::thread::spawn(move || {
                for root in &slow_roots {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Err(err) =
                        crate::reconcile::reconcile_shared(root, &updater, &stop, &mut |p| {
                            on_progress(p)
                        })
                    {
                        crate::diag::log_warn(
                            "watch",
                            tr!(
                                "启动对账 {} 失败: {err:#}",
                                crate::display_path(&root.to_string_lossy())
                            ),
                        );
                    }
                }
                // 混合车道下 fast_roots 至少已有 1 个健康根在线，因此即使 slow_roots 当前全是离线移动盘，
                // 也允许慢车道以 allow_all_initially_offline=true 驻留后台周期探测热补挂。
                let (tx, rx) = std::sync::mpsc::channel::<WatchEvent>();
                match NotifyEventSource.watch_with_policy(&slow_roots, tx, true) {
                    Ok(guard) => {
                        if let Err(err) = run_watch_loop_with_guard(
                            guard,
                            rx,
                            &slow_roots,
                            updater,
                            stop,
                            DEFAULT_OFFLINE_PROBE_INTERVAL,
                            move |p| on_progress(p),
                        ) {
                            crate::diag::log_warn("watch", tr!("慢车道监听退出: {err:#}"));
                        }
                    }
                    Err(err) => {
                        crate::diag::log_warn("watch", tr!("慢车道监听器创建失败: {err:#}"));
                    }
                }
            }))
        };

        let volume_starts = volume_starts.expect("上面已经判空");
        let result = run_fast_with_slow_fallback(
            &fast_roots,
            updater,
            stop,
            on_progress.clone(),
            |fast_roots, updater, stop, on_progress| {
                crate::usn::run_fast_lane(
                    index_dir,
                    fast_roots,
                    volume_starts,
                    updater,
                    stop,
                    on_progress,
                )
            },
        );

        if let Some(handle) = slow_handle {
            let _ = handle.join();
        }
        result
    }
}

/// 运行快车道主循环；一旦快车道启动失败或运行期因 USN Journal 回绕（如 `ERROR_JOURNAL_ENTRY_DELETED`）返回 `Err`，
/// 自动对各在线根补跑一次 `reconcile` 追平断档，并无缝切入 `NotifyEventSource` 慢车道继续常驻监听（不中断 `OcrPipeline`）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn run_fast_with_slow_fallback(
    fast_roots: &[PathBuf],
    updater: Arc<Mutex<IndexUpdater>>,
    stop: Arc<AtomicBool>,
    on_progress: Arc<dyn Fn(WatchProgress) + Send + Sync>,
    run_fast: impl FnOnce(
        &[PathBuf],
        Arc<Mutex<IndexUpdater>>,
        Arc<AtomicBool>,
        Arc<dyn Fn(WatchProgress) + Send + Sync>,
    ) -> Result<()>,
) -> Result<()> {
    let updater_for_fallback = updater.clone();
    let stop_for_fallback = stop.clone();
    let on_progress_for_fallback = on_progress.clone();

    match run_fast(fast_roots, updater, stop, on_progress) {
        Ok(()) => Ok(()),
        Err(err) => {
            if stop_for_fallback.load(Ordering::Relaxed) {
                return Ok(());
            }
            crate::diag::log_warn(
                "watch",
                tr!("快车道异常退出，自动补跑对账并切入 walkdir + notify 慢车道继续监听: {err:#}"),
            );
            for root in fast_roots {
                if stop_for_fallback.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if let Err(rec_err) = crate::reconcile::reconcile_shared(
                    root,
                    &updater_for_fallback,
                    &stop_for_fallback,
                    &mut |p| on_progress_for_fallback(p),
                ) {
                    crate::diag::log_warn(
                        "watch",
                        tr!(
                            "快车道降级补账 {} 失败: {rec_err:#}",
                            crate::display_path(&root.to_string_lossy())
                        ),
                    );
                }
            }
            let (tx, rx) = std::sync::mpsc::channel::<WatchEvent>();
            let guard = NotifyEventSource.watch_with_policy(fast_roots, tx, true)?;
            run_watch_loop_with_guard(
                guard,
                rx,
                fast_roots,
                updater_for_fallback,
                stop_for_fallback,
                DEFAULT_OFFLINE_PROBE_INTERVAL,
                move |p| on_progress_for_fallback(p),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_backoff_follows_exponential_ladder_up_to_5s_cap() {
        assert_eq!(retry_backoff_duration(0), Duration::ZERO);
        assert_eq!(retry_backoff_duration(1), Duration::from_millis(250));
        assert_eq!(retry_backoff_duration(2), Duration::from_millis(500));
        assert_eq!(retry_backoff_duration(3), Duration::from_millis(1_000));
        assert_eq!(retry_backoff_duration(4), Duration::from_millis(2_000));
        assert_eq!(retry_backoff_duration(5), Duration::from_millis(5_000));
        assert_eq!(retry_backoff_duration(99), Duration::from_millis(5_000));
    }

    #[test]
    fn drain_pending_channel_deduplicates_event_storm_while_preserving_received_callbacks() {
        let root = if cfg!(windows) {
            PathBuf::from(r"C:\watch")
        } else {
            PathBuf::from("/watch")
        };
        let (tx, rx) = std::sync::mpsc::channel();
        for round in 0..600 {
            let p = root.join(format!("hot_{}.rs", round % 10));
            tx.send(WatchEvent::Upsert(p)).unwrap();
        }
        drop(tx);

        let mut debouncer = Debouncer::new(vec![root]);
        let mut received_callbacks = 0usize;
        let (drained, closed) = drain_pending_channel(&rx, &mut debouncer, &mut |p| {
            if matches!(p, WatchProgress::Received(_)) {
                received_callbacks += 1;
            }
        });
        assert_eq!(drained, 600);
        assert!(closed);
        assert_eq!(
            received_callbacks, 600,
            "每条排干事件都必须触发 Received 以维持 USN CursorSync FIFO 对齐"
        );
        assert_eq!(
            debouncer.len(),
            10,
            "600 条重复风暴事件应在防抖队列内折叠为 10 个唯一文件路径"
        );
    }

    #[cfg(windows)]
    #[test]
    fn emit_upsert_and_rename_skip_ntfs_junctions() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let watched = sandbox.path().join("watched");
        let outside = sandbox.path().join("outside");
        std::fs::create_dir_all(&watched)?;
        std::fs::create_dir_all(&outside)?;
        let old_file = watched.join("old.md");
        std::fs::write(&old_file, "old")?;

        let junc = watched.join("junc_dir");
        let mk = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&outside)
            .output()?;
        assert!(mk.status.success());

        let (tx, rx) = std::sync::mpsc::channel();
        emit_upsert(&junc, &tx);
        assert!(
            rx.try_recv().is_err(),
            "慢车道 emit_upsert 遇到联接点应直接跳过不入队"
        );

        translate_rename(RenameMode::Both, &[old_file.clone(), junc], &tx);
        let ev = rx.try_recv().expect("重命名到联接点应至少清理旧名");
        assert_eq!(ev, WatchEvent::RemoveDir(old_file));
        assert!(
            rx.try_recv().is_err(),
            "重命名目标为联接点时不得再发出新路径 Upsert"
        );
        Ok(())
    }

    #[test]
    fn watch_roots_auto_skips_orphan_wipe_when_meta_json_is_unreadable_or_corrupt() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let index_dir = sandbox.path().join("idx");
        let root_a = sandbox.path().join("root_a");
        let root_b = sandbox.path().join("root_b");
        std::fs::create_dir_all(&root_a)?;
        std::fs::create_dir_all(&root_b)?;
        std::fs::write(root_a.join("a.md"), "alpha_preserved_token")?;
        std::fs::write(root_b.join("b.md"), "beta_preserved_token")?;

        crate::rebuild_index(&index_dir, &root_a)?;
        {
            let mut up = IndexUpdater::open(&index_dir)?;
            crate::add_root(&index_dir, &root_b, &mut up)?;
        }

        let updater = Arc::new(Mutex::new(IndexUpdater::open(&index_dir)?));
        // 打开 IndexUpdater 之后人为破坏兄弟 meta.json（模拟读取 meta.json 失败/异常），
        // 再以单根 &[root_a] 启动并立即 stop：孤儿清理必须跳过，绝不能误删 root_b！
        let meta_file = index_dir.with_file_name("idx-meta.json");
        let backup = std::fs::read(&meta_file)?;
        std::fs::write(&meta_file, b"{corrupt-meta-during-watch-start")?;

        let stop = Arc::new(AtomicBool::new(true));
        watch_roots_auto(
            &index_dir,
            std::slice::from_ref(&root_a),
            updater.clone(),
            stop,
            |_| {},
        )?;
        drop(updater);
        std::fs::write(&meta_file, &backup)?;

        let searcher = crate::Searcher::open(&index_dir)?;
        assert_eq!(searcher.search("alpha_preserved_token", 10)?.len(), 1);
        assert_eq!(
            searcher.search("beta_preserved_token", 10)?.len(),
            1,
            "读取 meta.json 失败时必须跳过 reconcile_orphans，保护其它注册根不被误删"
        );
        Ok(())
    }

    #[test]
    fn fast_lane_runtime_error_reconciles_gap_and_falls_back_to_notify_slow_lane() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let index_dir = sandbox.path().join("idx");
        let root = sandbox.path().join("watched_root");
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("seed.md"), "fast_fallback_seed")?;
        crate::rebuild_index(&index_dir, &root)?;

        let canonical_root = root.canonicalize()?;
        let updater = Arc::new(Mutex::new(IndexUpdater::open(&index_dir)?));
        let stop = Arc::new(AtomicBool::new(false));
        let roots = vec![canonical_root.clone()];

        let handle = {
            let updater = updater.clone();
            let stop = stop.clone();
            let canonical_root = canonical_root.clone();
            std::thread::spawn(move || {
                run_fast_with_slow_fallback(
                    &roots,
                    updater,
                    stop,
                    Arc::new(|_| {}),
                    move |_roots, _updater, _stop, _on_progress| {
                        // 模拟运行期 USN Journal 回绕期间漏掉了一次磁盘写入，紧接着快车道报 ERROR_JOURNAL_ENTRY_DELETED 退出。
                        std::fs::write(
                            canonical_root.join("gap_missed_by_usn_wrap.md"),
                            "usn_wrap_reconciled_token_551",
                        )?;
                        anyhow::bail!(
                            "模拟 FSCTL_READ_USN_JOURNAL 失败: ERROR_JOURNAL_ENTRY_DELETED"
                        )
                    },
                )
            })
        };

        // 1) 等待降级路径自动跑完 reconcile 追平 USN 回绕断档文件：
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut reconciled = false;
        while Instant::now() < deadline {
            if let Ok(s) = crate::Searcher::open(&index_dir)
                && let Ok(hits) = s.search("usn_wrap_reconciled_token_551", 10)
                && hits.len() == 1
            {
                reconciled = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            reconciled,
            "快车道报错后必须自动补跑 reconcile 追平断档文件"
        );

        // 2) 给接管的 NotifyEventSource 留一点挂载余量，再写一个新文件验证慢车道常驻监听已无缝接力：
        std::thread::sleep(Duration::from_millis(250));
        std::fs::write(
            canonical_root.join("live_on_notify_fallback.md"),
            "notify_takeover_live_token_662",
        )?;

        let deadline2 = Instant::now() + Duration::from_secs(10);
        let mut live_caught = false;
        while Instant::now() < deadline2 {
            if let Ok(s) = crate::Searcher::open(&index_dir)
                && let Ok(hits) = s.search("notify_takeover_live_token_662", 10)
                && hits.len() == 1
            {
                live_caught = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            live_caught,
            "快车道异常降级后 NotifyEventSource 慢车道必须无缝接管后续实时变更"
        );

        stop.store(true, Ordering::Relaxed);
        handle
            .join()
            .expect("fallback watch thread should not panic")?;
        Ok(())
    }

    #[test]
    fn root_moved_updates_tracked_roots_for_lost_callback() -> Result<()> {
        let from = PathBuf::from(r"\\?\E:\docs");
        let to = PathBuf::from(r"\\?\F:\docs");
        let watcher = notify::recommended_watcher(|_| {})?;
        let tracked_roots = Arc::new(Mutex::new(vec![from.clone()]));
        let lost = Arc::new(Mutex::new(Vec::new()));
        let mut guard = NotifyGuard {
            watcher,
            index_dir: None,
            watched_roots: Vec::new(),
            offline_roots: vec![from.clone()],
            tracked_roots: tracked_roots.clone(),
            lost: lost.clone(),
        };

        guard.root_moved(&RootMove {
            from: from.clone(),
            to: to.clone(),
        });
        assert_eq!(guard.offline_roots, vec![to.clone()]);

        // 迁走后旧盘符的事件不再记入 lost，新盘符（含不带 `\\?\` 的路径）会记入。
        record_lost_root_paths(&[from], &tracked_roots, &lost);
        assert!(lost.lock().unwrap().is_empty());

        let to_plain = PathBuf::from(crate::display_path(&to.to_string_lossy()));
        record_lost_root_paths(std::slice::from_ref(&to_plain), &tracked_roots, &lost);
        assert_eq!(*lost.lock().unwrap(), vec![to_plain]);
        Ok(())
    }
}
