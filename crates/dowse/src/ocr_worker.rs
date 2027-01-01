//! OCR 后台 worker 池：[`OcrPipeline::start`] 启动几个线程持续从
//! [`crate::OcrQueue`] 取图片识别、批量写回索引（攒够一批或超过时间窗口才
//! commit 一次，避免逐张 commit 打爆磁盘 IO）。[`drain_ocr_queue`] 是一次性
//! 处理完当前排队图片的薄封装，给 CLI 等不需要常驻后台线程的场景用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::ocr;
use crate::ocr_queue::{OcrQueue, PopOutcome};
use crate::updater::IndexUpdater;

/// worker 池线程数范围。设计文档的性能预算按 4 worker 估算（约 30 张/秒吞吐），
/// 2 是下限——低于这个数就没有"池"的意义了。
pub(crate) const MIN_WORKERS: usize = 2;
pub(crate) const MAX_WORKERS: usize = 4;

/// CLI/托盘启动 OCR 管线时的默认线程数。
pub const DEFAULT_WORKERS: usize = MAX_WORKERS;

/// 队列空时的轮询间隔：避免 worker 忙等吃满一个核心。OCR 是低优先级后台任务，
/// 晚 200ms 发现新入队的图片完全不影响"一分钟内可搜到"的验收标准。
const IDLE_POLL: Duration = Duration::from_millis(200);

/// OCR 结果写回索引的批次上限：攒够这么多张识别结果就提交一次，不用等到
/// 时间窗口。v0.6.1 之前是每识别完一张图就单独 commit 一次——15k 张图片
/// 对应 15k 次重量级 tantivy commit（每次都重写段元文件、可能触发合并），
/// 磁盘 IO 被打爆，现场表现为窗口唤起卡顿数秒、进程在高频建删文件时更容易
/// 撞上杀软实时扫描而崩溃。批量提交把 commit 次数从"每张一次"降到
/// "每 32 张（或 5 秒，先到者）一次"，量级上差两个数量级。
const OCR_BATCH_MAX: usize = 32;
/// 批次的时间窗口上限：哪怕图片识别得慢、迟迟凑不够 32 张，也不能让第一张
/// 识别完的结果在内存里等太久才落盘可搜——5 秒比设计文档"新增文件一分钟内
/// 可搜"的验收预算还有余量，同时足够把大多数正常吞吐下的一批 32 张
/// 图片自然凑满（约 30 张/秒的预算下一秒多就够一批）。
const OCR_BATCH_WINDOW: Duration = Duration::from_secs(5);
/// `OcrPipeline::stop` 发出 `IAsyncInfo::Cancel()` 后等待 worker 线程退出的宽限期：
/// 正常取消百毫秒内即可退完；若撞上极端 WIC 驱动死锁超出 3s，关闭共享提交闸门并安全分离僵死线程。
const STOP_GRACE_TIMEOUT: Duration = Duration::from_secs(3);

type CommitGate = Mutex<Option<Arc<Mutex<IndexUpdater>>>>;

struct WorkerPoolLifecycle {
    active_count: AtomicUsize,
    lock: Mutex<usize>,
    cvar: Condvar,
}

impl WorkerPoolLifecycle {
    fn new() -> Self {
        Self {
            active_count: AtomicUsize::new(0),
            lock: Mutex::new(0),
            cvar: Condvar::new(),
        }
    }

    fn on_worker_spawn(&self) {
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard += 1;
        self.active_count.fetch_add(1, Ordering::AcqRel);
    }

    fn on_worker_exit(&self) {
        self.active_count.fetch_sub(1, Ordering::AcqRel);
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = guard.saturating_sub(1);
        if *guard == 0 {
            self.cvar.notify_all();
        }
    }

    fn active(&self) -> usize {
        self.active_count.load(Ordering::Acquire)
    }

    fn wait_all_exited(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        while *guard > 0 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next_guard, _) = self
                .cvar
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
        true
    }
}

struct ActiveWorkerGuard(Arc<WorkerPoolLifecycle>);

impl Drop for ActiveWorkerGuard {
    fn drop(&mut self) {
        self.0.on_worker_exit();
    }
}

/// OCR 后台管线句柄：持有 worker 线程，`stop()` 时触发 `IAsyncInfo::Cancel()` 即时中断在途识别，
/// 将被取消的任务无损退回 `pending` 并在有界宽限期内刷盘释放 `IndexUpdater`。
pub struct OcrPipeline {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
    lifecycle: Arc<WorkerPoolLifecycle>,
    commit_gate: Arc<CommitGate>,
    shared_batch: Arc<Mutex<SharedOcrBatch>>,
    queue: Arc<OcrQueue>,
    counters: Arc<WorkerCounters>,
    on_progress: Arc<dyn Fn(usize) + Send + Sync>,
}

/// 单个 OCR 管线运行期间的共享批次状态，让所有 worker 线程把结果合并进
/// 同一个批次一次 commit，大幅降低 Tantivy 段碎片与杀软文件锁冲突概率。
#[derive(Default)]
struct SharedOcrBatch {
    items: Vec<(PathBuf, i64, u64, String)>,
    batch_started: Option<Instant>,
    dirty_queue_since_save: usize,
}

impl SharedOcrBatch {
    fn push_item(&mut self, item: (PathBuf, i64, u64, String)) {
        if self.batch_started.is_none() {
            self.batch_started = Some(Instant::now());
        }
        self.items.push(item);
    }

    fn mark_dirty_non_item(&mut self) {
        if self.batch_started.is_none() {
            self.batch_started = Some(Instant::now());
        }
        self.dirty_queue_since_save += 1;
    }

    fn should_flush(&self, idle_and_drained: bool, force: bool) -> (bool, bool) {
        let window_elapsed = self
            .batch_started
            .is_some_and(|t| t.elapsed() >= OCR_BATCH_WINDOW);
        let flush_items = !self.items.is_empty()
            && (force || idle_and_drained || self.items.len() >= OCR_BATCH_MAX || window_elapsed);
        let save_dirty_only = !flush_items
            && self.dirty_queue_since_save > 0
            && (force
                || idle_and_drained
                || self.dirty_queue_since_save >= OCR_BATCH_MAX
                || window_elapsed);
        (flush_items, save_dirty_only)
    }

    fn take_items(&mut self) -> Vec<(PathBuf, i64, u64, String)> {
        self.dirty_queue_since_save = 0;
        if !self.items.is_empty() {
            self.batch_started = None;
        }
        std::mem::take(&mut self.items)
    }

    fn take_dirty_only(&mut self) -> bool {
        if self.dirty_queue_since_save == 0 {
            return false;
        }
        self.dirty_queue_since_save = 0;
        if self.items.is_empty() {
            self.batch_started = None;
        }
        true
    }

    fn is_clean(&self) -> bool {
        self.items.is_empty() && self.dirty_queue_since_save == 0
    }
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 单个 OCR 管线运行期间的成功/失败计数器（主要给 `drain_ocr_queue` 返回准确统计）。
#[derive(Default)]
struct WorkerCounters {
    succeeded: AtomicUsize,
    failed: AtomicUsize,
}

impl OcrPipeline {
    /// 启动 worker 池。系统没有任何 OCR 语言包时返回 None（打印一行日志，管线
    /// 整体不启动、不崩溃）——调用方据此可以让托盘/浮窗提示用户，而不是硬报错
    /// （设计文档"降级与错误处理"一节）。
    ///
    /// `on_progress` 在每次一批识别结果成功写回索引后被调用一次，参数是调用
    /// 那一刻队列里还剩多少张待处理——前端"另有 N 张图片在后台识别"那行字
    /// 靠这个活起来（v0.6.1 之前这个数字是重建完成那一刻的静态快照，从不刷新）。
    /// 可能从多个 worker 线程并发调用，必须 `Send + Sync`；不需要进度回调的
    /// 调用方（`drain_ocr_queue`、CLI 的一次性场景）传 `|_| {}` 即可。
    pub fn start(
        updater: Arc<Mutex<IndexUpdater>>,
        index_dir: PathBuf,
        worker_count: usize,
        on_progress: impl Fn(usize) + Send + Sync + 'static,
    ) -> Option<Self> {
        Self::start_with_counters(
            updater,
            index_dir,
            worker_count,
            Arc::new(WorkerCounters::default()),
            Arc::new(AtomicUsize::new(0)),
            on_progress,
        )
    }

    fn start_with_counters(
        updater: Arc<Mutex<IndexUpdater>>,
        index_dir: PathBuf,
        worker_count: usize,
        counters: Arc<WorkerCounters>,
        in_flight: Arc<AtomicUsize>,
        on_progress: impl Fn(usize) + Send + Sync + 'static,
    ) -> Option<Self> {
        if !ocr::is_available() {
            crate::diag::log_info(
                "ocr",
                crate::i18n::tr_str(
                    "未检测到可用的 OCR 语言包，OCR 管线已停用（截图/图片文字不会被索引）",
                ),
            );
            return None;
        }

        let queue = OcrQueue::for_index_dir(&index_dir);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_count = worker_count.clamp(MIN_WORKERS, MAX_WORKERS);
        let on_progress: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(on_progress);
        let shared_batch = Arc::new(Mutex::new(SharedOcrBatch::default()));
        let lifecycle = Arc::new(WorkerPoolLifecycle::new());
        let commit_gate: Arc<CommitGate> = Arc::new(Mutex::new(Some(updater)));

        let handles = (0..worker_count)
            .map(|_| {
                lifecycle.on_worker_spawn();
                let worker_guard = ActiveWorkerGuard(lifecycle.clone());
                let commit_gate = commit_gate.clone();
                let queue = queue.clone();
                let stop = stop.clone();
                let counters = counters.clone();
                let in_flight = in_flight.clone();
                let shared_batch = shared_batch.clone();
                let on_progress = on_progress.clone();
                std::thread::spawn(move || {
                    worker_loop(
                        worker_guard,
                        queue,
                        commit_gate,
                        stop,
                        counters,
                        in_flight,
                        shared_batch,
                        on_progress,
                    )
                })
            })
            .collect();

        Some(Self {
            stop,
            handles,
            lifecycle,
            commit_gate,
            shared_batch,
            queue,
            counters,
            on_progress,
        })
    }

    pub(crate) fn active_workers(&self) -> usize {
        self.lifecycle.active()
    }

    pub(crate) fn is_batch_clean(&self) -> bool {
        self.shared_batch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_clean()
    }

    /// 通知所有 worker 立即取消在途 WinRT 识别、把已完成批次刷回索引并落盘队列进度。
    /// 若遇到底层 WIC 驱动死锁超出 `STOP_GRACE_TIMEOUT`（3s），关闭共享提交闸门并释放 `IndexUpdater`
    /// 引用，确保迟到的僵死线程绝不再触碰 `IndexUpdater` 或持有写锁。
    pub fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let all_exited = self.lifecycle.wait_all_exited(STOP_GRACE_TIMEOUT);
        if all_exited {
            for handle in self.handles {
                let _ = handle.join();
            }
        } else {
            crate::diag::log_warn(
                "ocr",
                tr!(
                    "OCR 管线停止等待满 {:?} 仍有 {} 个 worker 未退出，关闭提交闸门并安全分离线程",
                    STOP_GRACE_TIMEOUT,
                    self.lifecycle.active()
                ),
            );
        }

        // 关闭共享提交闸门并取出最后的 `IndexUpdater` 引用，刷掉任何残留已完成项并持久化队列状态。
        let updater_opt = {
            let mut gate = self.commit_gate.lock().unwrap_or_else(|e| e.into_inner());
            gate.take()
        };
        if let Some(updater) = updater_opt {
            let mut items = self
                .shared_batch
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take_items();
            if !items.is_empty() {
                flush_batch(
                    &mut items,
                    &self.queue,
                    &updater,
                    &self.counters,
                    &self.on_progress,
                );
            } else if let Err(err) = self.queue.save() {
                crate::diag::log_warn("ocr", tr!("OCR 管线停止时队列落盘失败: {err:#}"));
            }
        }
    }
}

fn maybe_flush_shared(
    shared_batch: &Arc<Mutex<SharedOcrBatch>>,
    queue: &Arc<OcrQueue>,
    commit_gate: &Arc<CommitGate>,
    counters: &WorkerCounters,
    on_progress: &Arc<dyn Fn(usize) + Send + Sync>,
    idle_and_drained: bool,
    force: bool,
) {
    let gate_guard = commit_gate.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ref updater) = *gate_guard else {
        // 管线已过 stop 宽限期并关闭闸门：将任何迟到产出退回队列并落盘，绝不再碰 IndexUpdater。
        let leftover = shared_batch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_items();
        if !leftover.is_empty() {
            for (path, mtime, size, _) in leftover {
                queue.requeue_cancelled(path, mtime, size);
            }
            let _ = queue.save();
        }
        return;
    };

    let (items, dirty_only) = {
        let mut guard = shared_batch.lock().unwrap_or_else(|e| e.into_inner());
        let (flush_items, save_dirty_only) = guard.should_flush(idle_and_drained, force);
        if flush_items {
            (Some(guard.take_items()), false)
        } else if save_dirty_only {
            (None, guard.take_dirty_only())
        } else {
            (None, false)
        }
    };

    if let Some(mut to_commit) = items {
        flush_batch(&mut to_commit, queue, updater, counters, on_progress);
    } else if dirty_only && let Err(err) = queue.save() {
        crate::diag::log_warn("ocr", tr!("OCR 队列进度落盘失败: {err:#}"));
    }
}

fn panic_payload_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// 单个 worker 的主循环：独占创建一个 OcrEngine（绝不跨线程共享），不断从队列取
/// 图片、识别、清洗，识别结果统一攒进进程级共享批次 `shared_batch`，凑够
/// `OCR_BATCH_MAX` 张、超过 `OCR_BATCH_WINDOW` 或队列与在途任务全部清零时一次性
/// 写回索引，减少多 worker 各自提交导致的段碎片与杀软冲突。
#[allow(clippy::too_many_arguments)]
fn worker_loop(
    _active_guard: ActiveWorkerGuard,
    queue: Arc<OcrQueue>,
    commit_gate: Arc<CommitGate>,
    stop: Arc<AtomicBool>,
    counters: Arc<WorkerCounters>,
    in_flight: Arc<AtomicUsize>,
    shared_batch: Arc<Mutex<SharedOcrBatch>>,
    on_progress: Arc<dyn Fn(usize) + Send + Sync>,
) {
    let engine = match ocr::create_engine() {
        Ok(engine) => engine,
        Err(err) => {
            crate::diag::log_error(
                "ocr",
                tr!("OCR worker 创建引擎失败，该 worker 退出: {err:#}"),
            );
            return;
        }
    };

    loop {
        if stop.load(Ordering::Relaxed) {
            maybe_flush_shared(
                &shared_batch,
                &queue,
                &commit_gate,
                &counters,
                &on_progress,
                true,
                true,
            );
            return;
        }

        // 先占位 in_flight 再 pop_next，杜绝在 pop 与 fetch_add 之间的空窗期
        // 被其他 worker 误判为 pending==0 && in_flight==0 而提前刷出半批。
        in_flight.fetch_add(1, Ordering::AcqRel);
        let guard = InFlightGuard(in_flight.clone());
        let next_job = queue.pop_next();

        match next_job {
            PopOutcome::Quarantined { path } => {
                crate::diag::log_warn(
                    "ocr",
                    tr!(
                        "文件此前连续在 OCR 途中引发非正常中断，已自动隔离标记失败: {}",
                        crate::display_path(&path.to_string_lossy())
                    ),
                );
                counters.failed.fetch_add(1, Ordering::Relaxed);
                shared_batch
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .mark_dirty_non_item();
                on_progress(queue.pending_len());
                drop(guard);
                let idle_and_drained =
                    queue.pending_len() == 0 && in_flight.load(Ordering::Acquire) == 0;
                maybe_flush_shared(
                    &shared_batch,
                    &queue,
                    &commit_gate,
                    &counters,
                    &on_progress,
                    idle_and_drained,
                    false,
                );
            }
            PopOutcome::Job {
                path,
                mtime,
                size,
                prior_crashes: _,
            } => {
                if crate::cloud::should_skip_path(&path, &crate::rules::active_rules()) {
                    crate::diag::log_info(
                        "ocr",
                        tr!(
                            "跳过云端占位图片（未下载到本地，不触发自动下载）: {}",
                            crate::display_path(&path.to_string_lossy())
                        ),
                    );
                    queue.discard_in_flight(&path, mtime, size);
                    shared_batch
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark_dirty_non_item();
                    on_progress(queue.pending_len());
                } else if queue.is_drive_missing(&path) {
                    // 盘不在或盘符已被别的盘占用，不读错盘也不记失败：原盘回来后对账会重新排队。
                    queue.discard_in_flight(&path, mtime, size);
                    shared_batch
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark_dirty_non_item();
                    on_progress(queue.pending_len());
                } else {
                    let recognized = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if ocr::is_pdf(&path) {
                            ocr::recognize_pdf_cancelable(
                                &engine,
                                &path,
                                crate::rules::active_rules().max_file_bytes(),
                                &stop,
                            )
                        } else {
                            ocr::recognize_cancelable(&engine, &path, &stop)
                                .map(|raw| ocr::dual_form_content(&raw))
                        }
                    }));

                    match recognized {
                        Ok(Ok(content)) => {
                            queue.finish_winrt_stage(&path, mtime, size);
                            shared_batch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push_item((path, mtime, size, content));
                        }
                        Ok(Err(err))
                            if ocr::is_ocr_cancelled(&err) || stop.load(Ordering::Relaxed) =>
                        {
                            // 响应停止信号中断：原样退回 pending 供下次会话继续识别，绝不误记为 Failed。
                            queue.requeue_cancelled(path, mtime, size);
                            shared_batch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .mark_dirty_non_item();
                        }
                        // 盘不在，不算识别失败：盘回来后对账会重新排队。
                        Ok(Err(_)) if queue.is_drive_missing(&path) => {
                            queue.discard_in_flight(&path, mtime, size);
                            shared_batch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .mark_dirty_non_item();
                            on_progress(queue.pending_len());
                        }
                        Ok(Err(err)) => {
                            crate::diag::log_warn(
                                "ocr",
                                tr!(
                                    "OCR 识别出错，记为失败（本次跳过，重建时可重试）{}: {err:#}",
                                    crate::display_path(&path.to_string_lossy())
                                ),
                            );
                            queue.mark_failed(path, mtime, size);
                            counters.failed.fetch_add(1, Ordering::Relaxed);
                            shared_batch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .mark_dirty_non_item();
                            on_progress(queue.pending_len());
                        }
                        Err(panic_payload) => {
                            let msg = panic_payload_message(panic_payload);
                            crate::diag::log_warn(
                                "ocr",
                                tr!(
                                    "OCR worker 捕获单文件识别 panic，已隔离标记失败 {}: {msg}",
                                    crate::display_path(&path.to_string_lossy())
                                ),
                            );
                            queue.mark_failed(path, mtime, size);
                            counters.failed.fetch_add(1, Ordering::Relaxed);
                            shared_batch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .mark_dirty_non_item();
                            on_progress(queue.pending_len());
                        }
                    }
                }
                // 先释放 in_flight 计数，再检查是否已全部排空并可一次性提交整批。
                drop(guard);
                let idle_and_drained =
                    queue.pending_len() == 0 && in_flight.load(Ordering::Acquire) == 0;
                maybe_flush_shared(
                    &shared_batch,
                    &queue,
                    &commit_gate,
                    &counters,
                    &on_progress,
                    idle_and_drained,
                    false,
                );
            }
            PopOutcome::Empty => {
                drop(guard);
                let idle_and_drained =
                    queue.pending_len() == 0 && in_flight.load(Ordering::Acquire) == 0;
                maybe_flush_shared(
                    &shared_batch,
                    &queue,
                    &commit_gate,
                    &counters,
                    &on_progress,
                    idle_and_drained,
                    false,
                );
                if stop.load(Ordering::Relaxed) {
                    maybe_flush_shared(
                        &shared_batch,
                        &queue,
                        &commit_gate,
                        &counters,
                        &on_progress,
                        true,
                        true,
                    );
                    return;
                }
                std::thread::sleep(IDLE_POLL);
                continue;
            }
        }

        if stop.load(Ordering::Relaxed) {
            maybe_flush_shared(
                &shared_batch,
                &queue,
                &commit_gate,
                &counters,
                &on_progress,
                true,
                true,
            );
            return;
        }
    }
}

/// 把攒够的一批 OCR 结果写回索引：成功就把整批标记为已处理（连同内容缓存）；
/// 写入端撞上非瞬时错误、重试耗尽后仍然失败（`commit_with_retry` 已经在
/// `stage_and_commit_ocr_batch` 内部处理过瞬时的杀软扫描冲突），就把整批
/// 原样退回待处理队列，下次 worker 循环会重新识别——不能像旧实现那样
/// 无论提交成不成功都调用 `mark_processed`，那样一旦写入端失败，后续的每
/// 一张图片都会被静默标记"已处理"却从未真正写进索引，永久丢失识别结果而
/// 且没有任何报错信号。批次清空、进度回调调用一次，不管成功还是失败——
/// 失败时 `queue.pending_len()` 会因为整批退回而不降反升，如实反映现状。
fn flush_batch(
    batch: &mut Vec<(PathBuf, i64, u64, String)>,
    queue: &Arc<OcrQueue>,
    updater: &Mutex<IndexUpdater>,
    counters: &WorkerCounters,
    on_progress: &Arc<dyn Fn(usize) + Send + Sync>,
) {
    let items = std::mem::take(batch);
    if items.is_empty() {
        return;
    }

    let commit_result = {
        let mut guard = updater.lock().unwrap_or_else(|e| e.into_inner());
        guard.stage_and_commit_ocr_batch(&items)
    };

    match commit_result {
        Ok(applied_indices) => {
            let applied_set: std::collections::HashSet<usize> =
                applied_indices.into_iter().collect();
            let count = applied_set.len();
            for (idx, (path, mtime, size, content)) in items.into_iter().enumerate() {
                if applied_set.contains(&idx) {
                    queue.mark_processed(path, mtime, size, content);
                } else {
                    queue.discard_in_flight(&path, mtime, size);
                }
            }
            counters.succeeded.fetch_add(count, Ordering::Relaxed);
        }
        Err(err) => {
            crate::diag::log_warn(
                "ocr",
                tr!(
                    "OCR 批量结果写入索引失败，{} 张退回队列下次重试: {err:#}",
                    items.len()
                ),
            );
            for (path, mtime, size, _content) in items {
                queue.requeue_cancelled(path, mtime, size);
            }
        }
    }

    if let Err(err) = queue.save() {
        crate::diag::log_warn("ocr", tr!("OCR 队列进度落盘失败: {err:#}"));
    }

    on_progress(queue.pending_len());
}

/// `drain_ocr_queue` 一次运行的统计结果。
#[derive(Debug, Clone, Copy, Default)]
pub struct OcrDrainStats {
    /// 系统是否有可用的 OCR 语言包；false 时下面的计数恒为 0，不算错误。
    pub available: bool,
    /// 本次成功识别并写回索引的图片数（不含读取/识别失败的条目）。
    pub processed: usize,
    /// 本次读取、解码或识别失败的图片数（记为失败态，下次重建时会自动重试）。
    pub failed: usize,
    /// 到时间上限还没轮到、留在队列里等常驻程序处理的图片数。
    pub remaining: usize,
}

/// 单次调用最多等这么久：避免一张损坏图片卡住识别、把 `dowse index` 挂死。
/// 超时后照样把已经处理完的部分落盘退出，剩下的留给下次 `dowse watch`/托盘常驻消化。
const DRAIN_TIMEOUT: Duration = Duration::from_secs(60);

/// 同步跑完 OCR 队列直到清空（`dowse index` 这类一次性命令用）：建完文本索引后
/// 紧接着启动 worker 池处理图片，直到队列见底再返回，让命令结束时索引就是完整
/// 可搜的状态，而不是留一堆图片在后台"回头再说"——常驻的托盘程序不需要这个，
/// 那边图片交给后台 worker 池慢慢消化就行（见设计文档"独立于文本管线"一节）。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::Path;
/// use dowse::{DEFAULT_WORKERS, drain_ocr_queue};
///
/// let stats = drain_ocr_queue(Path::new("./my-index"), DEFAULT_WORKERS)?;
/// if stats.available {
///     println!("处理了 {} 张图片", stats.processed);
/// } else {
///     println!("系统没有可用的 OCR 语言包，跳过");
/// }
/// # Ok(())
/// # }
/// ```
pub fn drain_ocr_queue(index_dir: &std::path::Path, worker_count: usize) -> Result<OcrDrainStats> {
    drain_ocr_queue_with_progress(index_dir, worker_count, |_, _| {})
}

/// 同 [`drain_ocr_queue`]，多一个进度回调：（已处理的图片数含失败，本次总数），数字变化时才调用。
pub fn drain_ocr_queue_with_progress(
    index_dir: &std::path::Path,
    worker_count: usize,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<OcrDrainStats> {
    if !ocr::is_available() {
        return Ok(OcrDrainStats {
            available: false,
            processed: 0,
            failed: 0,
            remaining: 0,
        });
    }

    let queue = OcrQueue::for_index_dir(index_dir);
    let before = queue.pending_len();
    if before == 0 {
        return Ok(OcrDrainStats {
            available: true,
            processed: 0,
            failed: 0,
            remaining: 0,
        });
    }

    let counters = Arc::new(WorkerCounters::default());
    let in_flight = Arc::new(AtomicUsize::new(0));
    let updater = Arc::new(Mutex::new(IndexUpdater::open(index_dir)?));
    let Some(pipeline) = OcrPipeline::start_with_counters(
        updater,
        index_dir.to_path_buf(),
        worker_count,
        counters.clone(),
        in_flight.clone(),
        |_| {},
    ) else {
        return Ok(OcrDrainStats {
            available: false,
            processed: 0,
            failed: 0,
            remaining: 0,
        });
    };

    let start = Instant::now();
    let mut reported = None;
    while (queue.pending_len() > 0
        || in_flight.load(Ordering::Acquire) > 0
        || !pipeline.is_batch_clean())
        && pipeline.active_workers() > 0
        && start.elapsed() < DRAIN_TIMEOUT
    {
        let left = queue.pending_len() + in_flight.load(Ordering::Acquire);
        let done = before.saturating_sub(left);
        if reported != Some(done) {
            on_progress(done, before);
            reported = Some(done);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    pipeline.stop();

    Ok(OcrDrainStats {
        available: true,
        processed: counters.succeeded.load(Ordering::Relaxed),
        failed: counters.failed.load(Ordering::Relaxed),
        remaining: queue.pending_len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_ocr_batch_aggregates_until_threshold_window_or_drain() {
        let mut batch = SharedOcrBatch::default();
        assert_eq!(batch.should_flush(false, false), (false, false));

        batch.push_item((PathBuf::from("a.png"), 1, 10, "alpha".to_string()));
        assert_eq!(batch.should_flush(false, false), (false, false));
        assert_eq!(batch.should_flush(true, false), (true, false));
        assert_eq!(batch.should_flush(false, true), (true, false));

        for i in 1..OCR_BATCH_MAX {
            batch.push_item((PathBuf::from(format!("{i}.png")), 1, 10, "x".to_string()));
        }
        assert_eq!(batch.should_flush(false, false), (true, false));
        let taken = batch.take_items();
        assert_eq!(taken.len(), OCR_BATCH_MAX);
        assert_eq!(batch.should_flush(true, true), (false, false));

        batch.mark_dirty_non_item();
        assert_eq!(batch.should_flush(false, false), (false, false));
        assert_eq!(batch.should_flush(true, false), (false, true));
        assert!(batch.take_dirty_only());
        assert!(!batch.take_dirty_only());
    }

    #[test]
    fn flush_batch_only_marks_processed_items_actually_applied_by_updater() -> anyhow::Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-ocr-flush-")
            .tempdir()?;
        let kept_img = root.path().join("kept.png");
        let gone_img = root.path().join("gone.png");
        std::fs::write(&kept_img, b"kept-png-data")?;
        std::fs::write(&gone_img, b"gone-png-data")?;

        crate::rebuild_index(index_dir.path(), root.path())?;
        let kept_canon = kept_img.canonicalize()?;
        let gone_canon = gone_img.canonicalize()?;
        let (k_mtime, k_size) = crate::indexer::file_stat(&kept_canon).unwrap();
        let (g_mtime, g_size) = crate::indexer::file_stat(&gone_canon).unwrap();

        let queue = OcrQueue::for_index_dir(index_dir.path());
        // 模拟 worker 已从 pending 取出两张图片，而在写回前 gone.png 已被用户删除。
        while queue.pop_pending().is_some() {}
        std::fs::remove_file(&gone_canon)?;
        queue.remove_path(&gone_canon);

        let updater = Mutex::new(IndexUpdater::open(index_dir.path())?);
        let counters = WorkerCounters::default();
        let on_progress: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(|_| {});
        let mut batch = vec![
            (
                kept_canon.clone(),
                k_mtime,
                k_size,
                "kept_ocr_text".to_string(),
            ),
            (
                gone_canon.clone(),
                g_mtime,
                g_size,
                "gone_ocr_text".to_string(),
            ),
        ];

        flush_batch(&mut batch, &queue, &updater, &counters, &on_progress);

        assert_eq!(counters.succeeded.load(Ordering::Relaxed), 1);
        assert_eq!(
            queue
                .cached_content(&kept_canon, k_mtime, k_size)
                .as_deref(),
            Some("kept_ocr_text")
        );
        assert!(
            queue.cached_content(&gone_canon, g_mtime, g_size).is_none(),
            "因磁盘已删被跳过的条目不得污染 OcrQueue::processed 缓存"
        );
        Ok(())
    }

    #[test]
    fn worker_pool_lifecycle_tracks_active_workers_and_wakes_immediately_on_exit() {
        let lifecycle = Arc::new(WorkerPoolLifecycle::new());
        lifecycle.on_worker_spawn();
        lifecycle.on_worker_spawn();
        assert_eq!(lifecycle.active(), 2);

        let lc1 = lifecycle.clone();
        let lc2 = lifecycle.clone();
        let h1 = std::thread::spawn(move || {
            let _g = ActiveWorkerGuard(lc1);
        });
        let h2 = std::thread::spawn(move || {
            let _g = ActiveWorkerGuard(lc2);
            let _ = std::panic::catch_unwind(|| panic!("worker panic guard test"));
        });
        h1.join().unwrap();
        h2.join().unwrap();

        let started = Instant::now();
        assert!(lifecycle.wait_all_exited(Duration::from_secs(3)));
        assert_eq!(lifecycle.active(), 0);
        assert!(started.elapsed() < Duration::from_millis(200));
    }
}
