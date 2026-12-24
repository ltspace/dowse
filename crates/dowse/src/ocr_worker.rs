//! OCR 后台 worker 池：[`OcrPipeline::start`] 启动几个线程持续从
//! [`crate::OcrQueue`] 取图片识别、批量写回索引（攒够一批或超过时间窗口才
//! commit 一次，避免逐张 commit 打爆磁盘 IO）。[`drain_ocr_queue`] 是一次性
//! 处理完当前排队图片的薄封装，给 CLI 等不需要常驻后台线程的场景用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::ocr;
use crate::ocr_queue::OcrQueue;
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

/// OCR 后台管线句柄：持有 worker 线程，stop() 时等待它们干净退出（当前正在跑的
/// 那一张 OCR 会跑完，不会被中途打断留下半张写坏的文档）。
pub struct OcrPipeline {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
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
            && (force
                || idle_and_drained
                || self.items.len() >= OCR_BATCH_MAX
                || window_elapsed);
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
                "未检测到可用的 OCR 语言包，OCR 管线已停用（截图/图片文字不会被索引）",
            );
            return None;
        }

        let queue = OcrQueue::for_index_dir(&index_dir);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_count = worker_count.clamp(MIN_WORKERS, MAX_WORKERS);
        let on_progress: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(on_progress);
        let shared_batch = Arc::new(Mutex::new(SharedOcrBatch::default()));

        let handles = (0..worker_count)
            .map(|_| {
                let updater = updater.clone();
                let queue = queue.clone();
                let stop = stop.clone();
                let counters = counters.clone();
                let in_flight = in_flight.clone();
                let shared_batch = shared_batch.clone();
                let on_progress = on_progress.clone();
                std::thread::spawn(move || {
                    worker_loop(
                        queue,
                        updater,
                        stop,
                        counters,
                        in_flight,
                        shared_batch,
                        on_progress,
                    )
                })
            })
            .collect();

        Some(Self { stop, handles })
    }

    /// 通知所有 worker 停止、并等它们退出。每个 worker 手头正在跑的那一次识别
    /// 会跑完（不会被中途打断），退出前各自把队列进度落一次盘。
    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        for handle in self.handles {
            let _ = handle.join();
        }
    }
}

fn maybe_flush_shared(
    shared_batch: &Arc<Mutex<SharedOcrBatch>>,
    queue: &Arc<OcrQueue>,
    updater: &Mutex<IndexUpdater>,
    counters: &WorkerCounters,
    on_progress: &Arc<dyn Fn(usize) + Send + Sync>,
    idle_and_drained: bool,
    force: bool,
) {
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
    } else if dirty_only
        && let Err(err) = queue.save()
    {
        crate::diag::log_warn("ocr", format!("OCR 队列进度落盘失败: {err:#}"));
    }
}

/// 单个 worker 的主循环：独占创建一个 OcrEngine（绝不跨线程共享），不断从队列取
/// 图片、识别、清洗，识别结果统一攒进进程级共享批次 `shared_batch`，凑够
/// `OCR_BATCH_MAX` 张、超过 `OCR_BATCH_WINDOW` 或队列与在途任务全部清零时一次性
/// 写回索引，减少多 worker 各自提交导致的段碎片与杀软冲突。
fn worker_loop(
    queue: Arc<OcrQueue>,
    updater: Arc<Mutex<IndexUpdater>>,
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
                format!("OCR worker 创建引擎失败，该 worker 退出: {err:#}"),
            );
            return;
        }
    };

    loop {
        // 先占位 in_flight 再 pop_pending，杜绝在 pop 与 fetch_add 之间的空窗期
        // 被其他 worker 误判为 pending==0 && in_flight==0 而提前刷出半批。
        in_flight.fetch_add(1, Ordering::AcqRel);
        let guard = InFlightGuard(in_flight.clone());
        let next_job = queue.pop_pending();

        match next_job {
            Some((path, mtime, size)) => {
                if crate::cloud::should_skip_path(&path, &crate::rules::active_rules()) {
                    crate::diag::log_info(
                        "ocr",
                        format!(
                            "跳过云端占位图片（未下载到本地，不触发自动下载）: {}",
                            crate::display_path(&path.to_string_lossy())
                        ),
                    );
                    shared_batch
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark_dirty_non_item();
                    on_progress(queue.pending_len());
                } else {
                    let recognized = if ocr::is_pdf(&path) {
                        ocr::recognize_pdf(
                            &engine,
                            &path,
                            crate::rules::active_rules().max_file_bytes(),
                        )
                    } else {
                        ocr::recognize(&engine, &path).map(|raw| ocr::dual_form_content(&raw))
                    };
                    match recognized {
                        Ok(content) => {
                            shared_batch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push_item((path, mtime, size, content));
                        }
                        Err(err) => {
                            crate::diag::log_warn(
                                "ocr",
                                format!(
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
                    }
                }
                // 先释放 in_flight 计数，再检查是否已全部排空并可一次性提交整批。
                drop(guard);
                let idle_and_drained =
                    queue.pending_len() == 0 && in_flight.load(Ordering::Acquire) == 0;
                maybe_flush_shared(
                    &shared_batch,
                    &queue,
                    &updater,
                    &counters,
                    &on_progress,
                    idle_and_drained,
                    false,
                );
            }
            None => {
                drop(guard);
                let idle_and_drained =
                    queue.pending_len() == 0 && in_flight.load(Ordering::Acquire) == 0;
                maybe_flush_shared(
                    &shared_batch,
                    &queue,
                    &updater,
                    &counters,
                    &on_progress,
                    idle_and_drained,
                    false,
                );
                if stop.load(Ordering::Relaxed) {
                    maybe_flush_shared(
                        &shared_batch,
                        &queue,
                        &updater,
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
                &updater,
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
        Ok(()) => {
            let count = items.len();
            for (path, mtime, size, content) in items {
                queue.mark_processed(path, mtime, size, content);
            }
            counters.succeeded.fetch_add(count, Ordering::Relaxed);
        }
        Err(err) => {
            crate::diag::log_warn(
                "ocr",
                format!(
                    "OCR 批量结果写入索引失败，{} 张退回队列下次重试: {err:#}",
                    items.len()
                ),
            );
            for (path, mtime, size, _content) in items {
                queue.enqueue(path, mtime, size);
            }
        }
    }

    if let Err(err) = queue.save() {
        crate::diag::log_warn("ocr", format!("OCR 队列进度落盘失败: {err:#}"));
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
    if !ocr::is_available() {
        return Ok(OcrDrainStats {
            available: false,
            processed: 0,
            failed: 0,
        });
    }

    let queue = OcrQueue::for_index_dir(index_dir);
    let before = queue.pending_len();
    if before == 0 {
        return Ok(OcrDrainStats {
            available: true,
            processed: 0,
            failed: 0,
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
        });
    };

    let start = Instant::now();
    while (queue.pending_len() > 0 || in_flight.load(Ordering::Acquire) > 0)
        && start.elapsed() < DRAIN_TIMEOUT
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    pipeline.stop();

    Ok(OcrDrainStats {
        available: true,
        processed: counters.succeeded.load(Ordering::Relaxed),
        failed: counters.failed.load(Ordering::Relaxed),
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
}
