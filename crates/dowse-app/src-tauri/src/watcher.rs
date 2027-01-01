use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dowse::{DEFAULT_WORKERS, IndexUpdater, OcrPipeline, watch_roots_auto};
use tauri::{AppHandle, Emitter, Manager};

use crate::indexing_status::{IndexingStatus, SyncSnapshot};

const SYNC_REPORT_INTERVAL: Duration = Duration::from_millis(250);

/// 常驻文件监听的启停控制器。托盘常驻程序启动时先对账、再挂实时监听。
///
/// 重建索引前**必须**先 `stop()`：它会置停止位并 join 后台线程，等 IndexWriter
/// 连同索引目录的文件句柄一起放掉——否则 Windows 上 `remove_dir_all` 删不掉正被
/// 占用的旧索引目录。重建完再 `start()` 盯住新索引根。
#[derive(Default)]
pub struct WatchController {
    inner: Mutex<Option<Running>>,
}

struct Running {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl WatchController {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    /// 启动"对账 + 实时监听"后台线程。已在跑就先停旧的（幂等）；roots 为空则什么都不做。
    /// `app` 用来把 OCR 后台管线的进度往外报——事件推给前端（症状 3：完成报告
    /// 那行"另有 N 张图片在后台识别"要能动起来）、状态写进 `IndexingStatus`
    /// （窗口重新呼出时可拉取的快照）、顺手刷新托盘 tooltip。
    pub fn start(&self, app: AppHandle, index_dir: PathBuf, roots: Vec<PathBuf>) {
        self.stop();
        if roots.is_empty() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let handle = std::thread::spawn(move || {
            watch_thread(app, index_dir, roots, stop_for_thread);
        });
        *self.inner.lock().expect("watch controller mutex poisoned") =
            Some(Running { stop, handle });
    }

    /// 停止监听并等后台线程退出，确保之后能安全删除/重建索引目录。幂等：没在跑就是空操作。
    pub fn stop(&self) {
        let running = self
            .inner
            .lock()
            .expect("watch controller mutex poisoned")
            .take();
        if let Some(Running { stop, handle }) = running {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }

    /// 退出程序专用：置停止位后最多等 `timeout`，返回后台线程是否已经收尾。
    ///
    /// 收到停止位后，启动对账会放弃正在读的文件并保存已经写好的部分，一般很快。但不能像
    /// [`Self::stop`] 那样无限期 join：读索引快照、枚举 MFT 这几步中途停不下来，磁盘也可能
    /// 很慢，期间进程会一直赖在内存里。超时后直接结束进程是安全的：没保存的索引写入会被
    /// 丢弃，OCR 队列是原子落盘，下次启动对账会补齐。
    pub fn stop_within(&self, timeout: Duration) -> bool {
        let running = self
            .inner
            .lock()
            .expect("watch controller mutex poisoned")
            .take();
        let Some(Running { stop, handle }) = running else {
            return true;
        };
        stop.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + timeout;
        while !handle.is_finished() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
}

/// 后台线程主体：开写入端 → 挂"自动选路径"的监听（内部先做启动对账/游标
/// 补账，再转实时监听），阻塞到 stop。
///
/// 启动对账这一步（里程碑 3 是"每个根 mtime 全扫"，里程碑 6 起改成
/// "按卷探测，有游标就补账追平、没有才全扫"）现在整个下沉到
/// `watch_roots_auto` 内部——它对每个根按卷判定快慢车道，快车道走 MFT
/// 重建路径表 + 游标补账，慢车道还是老的 mtime 全扫，两条路径产出的效果
/// 对调用方是一样的，这个函数不用再关心"该对账还是该补账"这种细节。
const MAX_SUMMARY_ROOTS: usize = 3;

fn summarize_roots(roots: &[PathBuf]) -> String {
    let clean: Vec<String> = roots
        .iter()
        .map(|r| dowse::display_path(&r.to_string_lossy()))
        .collect();
    if clean.len() <= MAX_SUMMARY_ROOTS {
        return format!(
            "启动常驻监听 ({} 个目录): {}",
            clean.len(),
            clean.join(", ")
        );
    }
    let head: Vec<String> = roots
        .iter()
        .take(MAX_SUMMARY_ROOTS)
        .map(|r| {
            r.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| dowse::display_path(&r.to_string_lossy()))
        })
        .collect();
    format!(
        "启动常驻监听 ({} 个目录): {} 等 (+{})",
        clean.len(),
        head.join(", "),
        clean.len().saturating_sub(MAX_SUMMARY_ROOTS)
    )
}

fn watch_thread(app: AppHandle, index_dir: PathBuf, roots: Vec<PathBuf>, stop: Arc<AtomicBool>) {
    crate::logging::log_info("watch", &summarize_roots(&roots));
    let updater = match IndexUpdater::open(&index_dir) {
        Ok(updater) => Arc::new(Mutex::new(updater)),
        Err(err) => {
            // 索引不存在/schema 需重建时开不了写入端：不启动监听，等用户重建后
            // 由 rebuild 流程再挂上。前端此时也会因 Searcher 打不开而引导重建。
            crate::logging::log_warn(
                "watch",
                &format!("打开索引写入端失败，未启动监听（索引可能需要重建）: {err:#}"),
            );
            return;
        }
    };

    // 常驻程序不赶时间：图片交给独立的后台 worker 池慢慢消化，跟文本监听并行
    // 跑、互不阻塞。没有可用语言包时返回 None，只打一行日志，不影响文本监听。
    let ocr_app = app.clone();
    let ocr_pipeline = OcrPipeline::start(
        updater.clone(),
        index_dir.clone(),
        DEFAULT_WORKERS,
        move |pending| report_ocr_progress(&ocr_app, pending),
    );
    if ocr_pipeline.is_none() {
        crate::logging::log_info("ocr", "未检测到可用的 OCR 语言包，OCR 管线已停用");
    }

    // 挂实时监听，阻塞到 stop 置位。提交后 Searcher 的 reader 自动重载，
    // 所以不用往前端推事件，搜索结果自然就追上了。
    let moved_app = app.clone();
    let moved_index = index_dir.clone();
    let last_report = Mutex::new(None);
    let on_progress = move |progress| match progress {
        dowse::WatchProgress::RootMoved(moved) => {
            on_root_moved(&moved_app, &moved_index, &moved);
        }
        dowse::WatchProgress::Syncing { root, progress } => {
            report_sync(&moved_app, &last_report, &root, &progress);
        }
        dowse::WatchProgress::SyncEnded { root } => {
            let root = dowse::display_path(&root.to_string_lossy());
            moved_app.state::<IndexingStatus>().end_sync(&root);
            publish_sync(&moved_app);
        }
        _ => {}
    };
    if let Err(err) = watch_roots_auto(&index_dir, &roots, updater, stop, on_progress) {
        crate::logging::log_error("watch", &format!("文件监听退出: {err:#}"));
    }

    // 文本监听停了，OCR 管线也跟着收尾——两者共用同一个后台线程的生命周期，
    // WatchController::stop() 的 join() 会等到这里才返回，保证重建索引前
    // OCR worker 也已经放掉了索引写入端的句柄。
    if let Some(pipeline) = ocr_pipeline {
        pipeline.stop();
    }
    crate::logging::log_info("watch", "常驻监听已停止");
}

/// 某个根目录的盘换了盘符：放行新路径的图片预览，让搜索端认得新的根列表，刷新托盘菜单。
fn on_root_moved(app: &AppHandle, index_dir: &std::path::Path, moved: &dowse::RootMove) {
    crate::logging::log_info(
        "watch",
        &format!(
            "盘符已变化: {} → {}",
            dowse::display_path(&moved.from.to_string_lossy()),
            dowse::display_path(&moved.to.to_string_lossy()),
        ),
    );
    crate::rebuild::sync_asset_protocol_roots(app, index_dir);
    if let Some(searcher) = app.state::<crate::state::SearchState>().acquire(index_dir)
        && let Err(err) = searcher.reload()
    {
        crate::logging::log_warn("watch", &format!("刷新根目录列表失败: {err:#}"));
    }
    crate::tray::refresh_menu(app);
}

/// 把目录同步的进度记下来并推给窗口和托盘。
fn report_sync(
    app: &AppHandle,
    last_report: &Mutex<Option<(Instant, &'static str)>>,
    root: &std::path::Path,
    progress: &dowse::IndexProgress,
) {
    let stage = progress.stage.as_str();
    {
        // 扫描时每秒能报上百次，界面用不着这么勤。换阶段时立刻报。
        let mut last = last_report.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|(at, s)| s == stage && at.elapsed() < SYNC_REPORT_INTERVAL) {
            return;
        }
        *last = Some((Instant::now(), stage));
    }
    app.state::<IndexingStatus>().set_sync(SyncSnapshot {
        root: dowse::display_path(&root.to_string_lossy()),
        stage,
        processed: progress.processed,
        total: progress.total,
    });
    publish_sync(app);
}

/// 把当前同步进度推给窗口和托盘；没有同步时推 `null`。
fn publish_sync(app: &AppHandle) {
    let sync = app.state::<IndexingStatus>().snapshot().sync;
    let _ = app.emit("dowse://sync-progress", sync);
    crate::tray::refresh_tooltip(app);
}

/// OCR worker 池每写回一批结果就调一次：更新 `IndexingStatus`（窗口下次呼出
/// 拉取用）、推一个事件给前端（窗口开着时实时刷新用）、顺手刷新托盘 tooltip
/// （窗口不开也能瞟一眼进度）——三处状态在这一个函数里一起同步，不会漏更新
/// 某一处。
fn report_ocr_progress(app: &AppHandle, pending: usize) {
    app.state::<IndexingStatus>().set_ocr_pending(pending);
    let _ = app.emit("dowse://ocr-progress", pending);
    crate::tray::refresh_tooltip(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller_with(body: impl FnOnce(Arc<AtomicBool>) + Send + 'static) -> WatchController {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let handle = std::thread::spawn(move || body(thread_stop));
        WatchController {
            inner: Mutex::new(Some(Running { stop, handle })),
        }
    }

    #[test]
    fn stop_within_gives_up_on_a_thread_that_ignores_the_stop_flag() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let controller = controller_with(move |_| {
            let _ = wait.recv();
        });
        assert!(!controller.stop_within(Duration::from_millis(50)));
        drop(release);
    }

    #[test]
    fn stop_within_waits_for_a_cooperative_thread() {
        let controller = controller_with(|stop| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        assert!(controller.stop_within(Duration::from_secs(5)));
        assert!(controller.stop_within(Duration::ZERO), "没在跑时是空操作");
    }

    fn make_roots(count: usize) -> Vec<PathBuf> {
        (0..count)
            .map(|i| PathBuf::from(format!(r"\\?\D:\Work\repo-{i}")))
            .collect()
    }

    #[test]
    fn summarize_roots_handles_all_counts_without_underflow() {
        let s0 = summarize_roots(&make_roots(0));
        assert_eq!(s0, "启动常驻监听 (0 个目录): ");

        let s1 = summarize_roots(&make_roots(1));
        assert_eq!(s1, r"启动常驻监听 (1 个目录): D:\Work\repo-0");

        let s3 = summarize_roots(&make_roots(3));
        assert_eq!(
            s3,
            r"启动常驻监听 (3 个目录): D:\Work\repo-0, D:\Work\repo-1, D:\Work\repo-2"
        );

        let s4 = summarize_roots(&make_roots(4));
        assert_eq!(
            s4,
            "启动常驻监听 (4 个目录): repo-0, repo-1, repo-2 等 (+1)"
        );

        let s5 = summarize_roots(&make_roots(5));
        assert_eq!(
            s5,
            "启动常驻监听 (5 个目录): repo-0, repo-1, repo-2 等 (+2)"
        );

        let s6 = summarize_roots(&make_roots(6));
        assert_eq!(
            s6,
            "启动常驻监听 (6 个目录): repo-0, repo-1, repo-2 等 (+3)"
        );
    }
}
