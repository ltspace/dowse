//! 增量更新写入端。[`IndexUpdater`] 持有索引唯一的 `IndexWriter`，把防抖后
//! 的一批变更（[`crate::PendingChange`]）落进索引，一批只 commit 一次
//! （[`IndexUpdater::apply`]，返回 [`BatchOutcome`]）。启动对账和实时监听
//! 必须共用同一个 `IndexUpdater`（宿主用 `Arc<Mutex<_>>` 串起来）——一个
//! 索引同一时刻只能有一个写入端。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tantivy::collector::{Count, DocSetCollector};
use tantivy::schema::Value;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

use crate::events::{PendingChange, PendingOp};
use crate::indexer::PROGRESS_INTERVAL;
use crate::indexer::{
    AddOutcome, FileRead, add_ocr_document_with_content, commit_index_tail,
    is_transient_writer_killed, read_file, read_files,
};
use crate::ocr::{is_image, is_pdf};
use crate::ocr_queue::OcrQueue;
use crate::read_ahead::{ReadAhead, Stopped};
use crate::{Fields, IndexProgress, IndexStage, build_schema, register_tokenizers};

/// 长驻写入端（`IndexUpdater`）撞上杀软扫描瞬时冲突时的重试参数。判据复用
/// `indexer::is_transient_writer_killed`——跟全量重建是同一个根因（见
/// `indexer.rs` 40d8437 的文档），但恢复手段不同：全量重建是"整次重来"（删
/// 目录重建一个全新的 IndexWriter），这里的 IndexWriter 是长期持有的对象，
/// 一旦被 tantivy 判定"已死"就永远死了，唯一的恢复手段是丢弃它未提交的部分、
/// 换一个新的写入端接着用（具体做法见 `reopen_writer` 的文档——不是"旧的先
/// drop 释放锁、新的再抢锁"这条路，那条路有构造性死锁）。重试次数比全量重建
/// 少（6 次而非 10 次）——增量批次/单张 OCR 结果本来就小，不需要像全量重建
/// 那样逐步收窄并发线程数，固定单线程写入本来就是默认；重试之间的退避节奏
/// 跟全量重建一致。
const WRITER_RETRIES: u32 = 6;
const WRITER_RETRY_BASE_DELAY: Duration = Duration::from_millis(300);
const WRITER_RETRY_MAX_DELAY: Duration = Duration::from_secs(3);
const WRITER_HEAP_BYTES: usize = 50 * 1024 * 1024;
const WRITER_OPEN_RETRIES: u32 = 5;
const WRITER_OPEN_RETRY_DELAY: Duration = Duration::from_millis(120);

/// 一批增量更新的处理结果，给日志/调试看。
#[derive(Debug, Default, Clone, Copy)]
pub struct BatchOutcome {
    /// 新增或修改成功入索引的文件数。
    pub upserted: usize,
    /// 删除的文档数（含目录前缀圈选删掉的每一篇）。
    pub removed: usize,
    /// upsert 时抽不出可索引文本被跳过的文件数（先删的动作照常生效）。
    pub skipped: usize,
}

#[derive(Debug)]
struct ApplyCancelledError;

impl std::fmt::Display for ApplyCancelledError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::tr_str("增量更新批次已响应停止信号取消"))
    }
}

impl std::error::Error for ApplyCancelledError {}

type RootMatcher = (
    PathBuf,
    crate::ignore_rules::IgnoreMatcher,
    crate::meta::RootOptions,
);

/// 读线程要用到的东西，不碰写入端。
struct ReadContext {
    index_dir: PathBuf,
    rules: Arc<crate::IndexRules>,
    roots: Vec<(PathBuf, crate::meta::RootOptions)>,
}

/// 要读的文件。
enum ReadJob {
    /// 单文件事件，还没经过排除规则。
    Event(PathBuf),
    /// 遍历目录得来的，已经按规则过滤过；附带所在根目录的策略。
    File(PathBuf, crate::meta::RootOptions),
}

impl ReadJob {
    fn path(&self) -> &Path {
        match self {
            Self::Event(path) | Self::File(path, _) => path,
        }
    }
}

/// 读好了、等着写进索引的文件。
enum Prepared {
    /// 按规则不该收录，OCR 记录也要清掉。
    Excluded,
    /// 云端文件还没下载，从索引里拿掉，但留着识别过的文字。
    NotDownloaded,
    File {
        read: FileRead,
        ocr_enabled: bool,
        /// 见 [`NotIndexed::no_text`]。
        no_text: Option<(i64, u64)>,
    },
}

impl ReadContext {
    fn ignore_matchers(&self) -> Vec<RootMatcher> {
        self.roots
            .iter()
            .map(|(root, opts)| {
                let matcher = crate::ignore_rules::IgnoreMatcher::with_global_patterns(
                    root,
                    opts.effective_respect_gitignore(&self.rules),
                    &self.rules.ignore_patterns,
                );
                (root.clone(), matcher, *opts)
            })
            .collect()
    }

    /// 几个线程提前读 `files`，按顺序返回。每个线程各有一份忽略规则缓存。
    fn read_ahead<'a, X, I: Iterator<Item = (X, Option<ReadJob>)>>(
        self: &Arc<Self>,
        files: I,
        threads: usize,
        stop: Option<&'a AtomicBool>,
    ) -> ReadAhead<'a, X, ReadJob, Prepared, I> {
        let (cost_context, context) = (self.clone(), self.clone());
        ReadAhead::new(
            files,
            threads,
            stop,
            move |job: &ReadJob| {
                let opts = match job {
                    ReadJob::Event(path) => cost_context.root_options(path),
                    ReadJob::File(_, opts) => *opts,
                };
                crate::read_ahead::memory_cost(job.path(), &cost_context.rules, opts)
            },
            move || {
                let context = context.clone();
                let mut matchers = None;
                move |job| match job {
                    ReadJob::Event(path) => {
                        let matchers = matchers.get_or_insert_with(|| context.ignore_matchers());
                        context.prepare_event(&path, matchers)
                    }
                    ReadJob::File(path, opts) => context.prepare(&path, opts),
                }
            },
        )
    }

    fn read_one(self: &Arc<Self>, path: &Path, stop: Option<&AtomicBool>) -> Result<Prepared> {
        let job = ((), Some(ReadJob::Event(path.to_path_buf())));
        match self.read_ahead(std::iter::once(job), 1, stop).next() {
            Some(Ok((_, Some(prepared)))) => Ok(prepared),
            _ => Err(anyhow::Error::new(ApplyCancelledError)),
        }
    }

    /// 文件所在根目录的策略；根目录嵌套时取最里面的。
    fn root_options(&self, path: &Path) -> crate::meta::RootOptions {
        let normalized = crate::meta::best_effort_normalize(path);
        self.roots
            .iter()
            .filter(|(root, _)| crate::meta::path_is_same_or_inside(&normalized, root))
            .max_by_key(|(root, _)| root.as_os_str().len())
            .map(|(_, opts)| *opts)
            .unwrap_or_default()
    }

    fn prepare(&self, path: &Path, opts: crate::meta::RootOptions) -> Prepared {
        if crate::cloud::is_symlink_path(path) || crate::secret_guard::is_sensitive_path(path) {
            return Prepared::Excluded;
        }
        if crate::cloud::should_skip_path(path, &self.rules) {
            return Prepared::NotDownloaded;
        }
        if let Ok(canon) = path.canonicalize()
            && (crate::secret_guard::is_sensitive_path(&canon)
                || crate::storage::is_storage_artifact(&canon, &self.index_dir))
        {
            return Prepared::Excluded;
        }
        let stat = crate::indexer::file_stat(path);
        let read = if crate::storage::is_storage_artifact(path, &self.index_dir) {
            FileRead::Skip(AddOutcome::Skipped)
        } else {
            read_file(path, &self.index_dir, &self.rules, opts)
        };
        let no_text = matches!(read, FileRead::Skip(_))
            .then_some(stat)
            .flatten()
            .filter(|_| crate::no_text::is_readable(path));
        Prepared::File {
            read,
            ocr_enabled: opts.effective_ocr_enabled(),
            no_text,
        }
    }

    /// notify/对账产生的单文件事件不像目录 walk 那样天然经过排除规则，写入前补齐
    /// 同一口径（含软链/联接点拒绝与已注册根边界强校验）。若旧版本曾误收录该路径，
    /// 写入时会先删掉，顺手完成自愈。
    fn prepare_event(&self, path: &Path, ignore_matchers: &mut [RootMatcher]) -> Prepared {
        let excluded = crate::storage::is_storage_artifact(path, &self.index_dir)
            || IndexUpdater::event_path_is_excluded(path, ignore_matchers, &self.rules, false)
            || crate::cloud::should_skip_path(path, &self.rules)
            || self.rules.is_path_ext_excluded(path);
        if excluded {
            return Prepared::Excluded;
        }
        self.prepare(path, self.root_options(path))
    }
}

/// 一次写到什么时候为止。
#[derive(Clone, Copy, Default)]
struct Limits<'a> {
    /// 置位就停手，正在读的文件也不等。
    stop: Option<&'a AtomicBool>,
    /// 提前停手时提交已完成的部分，而不是整批作废。
    keep_partial: bool,
    /// 写了这么久就先提交，剩下的下次再写。只在 `keep_partial` 时有效。
    max_duration: Option<Duration>,
}

/// [`IndexUpdater::apply_part`] 的结果。
pub(crate) struct Part {
    pub outcome: BatchOutcome,
    /// 从头数已经写完并提交的变更数。
    pub done: usize,
    pub not_indexed: Vec<NotIndexed>,
}

pub(crate) enum ApplyResult {
    Committed(BatchOutcome),
    Cancelled,
}

/// 增量更新器：持有索引的写入端 IndexWriter，把防抖后的一批变更落进索引，
/// 一批只 commit 一次（tantivy 的 commit 是重操作，绝不能一个文件一次）。
///
/// 一个索引同一时刻只能有一个 IndexWriter。启动对账和实时监听要共用同一个
/// IndexUpdater（宿主用 `Arc<Mutex<_>>` 串起来），别各开各的 writer——第二个
/// writer 会被 tantivy 的写锁挡住。搜索侧的 Searcher 用的是独立的只读 reader，
/// 提交后自动重载，所以更新/对账进行时索引照常可搜，不会被写入端锁死。
pub struct IndexUpdater {
    index: Index,
    writer: Option<IndexWriter>,
    fields: Fields,
    index_dir: PathBuf,
    storage_filter: crate::storage::StorageFilter,
    /// 对账期间收集没能收录的文件；平时为 `None`。
    not_indexed: Mutex<Option<Vec<NotIndexed>>>,
    // 声明在 `writer` 之后：确保 Drop 时先析构 Tantivy `IndexWriter` 释放 `.tantivy-writer.lock`，
    // 最后才释放跨进程 `<stem>-writer.lock`。
    _writer_lock: crate::meta::WriterLockGuard,
}

/// 对账时没能收录的文件。
pub(crate) struct NotIndexed {
    pub path: PathBuf,
    /// 读得到、只是没有文字时的 `(mtime, size)`；读不到时为 `None`。
    pub no_text: Option<(i64, u64)>,
}

impl IndexUpdater {
    /// 打开已有索引的写入端。先获取跨进程排他写入锁，再校验 schema 版本并打开当前激活代际目录。
    pub fn open(index_dir: &Path) -> Result<Self> {
        let writer_lock = crate::meta::acquire_writer_lock(index_dir)?;
        let data_dir = crate::meta::active_tantivy_dir(index_dir)?;
        // 把这个索引目录旁的规则加载为进程级当前生效规则：增量更新/启动对账都
        // 经由这个 updater，加载一次让运行期监听、对账整体尊重 rules.json
        // （无规则文件时加载到的就是默认值，行为不变）。
        crate::rules::load_active_rules(index_dir);
        let index = Index::open_in_dir(&data_dir)
            .context(crate::i18n::tr_str("打不开索引目录，先建一次索引再监听"))?;
        register_tokenizers(&index);
        let (_, fields) = build_schema();
        // 50MB 写缓冲：增量场景一批就几个到几千个文件，不用像全量重建那样开 200MB。
        let writer = index.writer(WRITER_HEAP_BYTES)?;
        let storage_filter = crate::storage::StorageFilter::new(index_dir);
        Ok(Self {
            index,
            writer: Some(writer),
            fields,
            index_dir: index_dir.to_path_buf(),
            storage_filter,
            not_indexed: Mutex::new(None),
            _writer_lock: writer_lock,
        })
    }

    fn writer_ref(&self) -> Result<&IndexWriter> {
        self.writer.as_ref().context(crate::i18n::tr_str(
            "索引写入端尚未就绪（可能正在重试恢复）",
        ))
    }

    fn writer_mut(&mut self) -> Result<&mut IndexWriter> {
        self.writer.as_mut().context(crate::i18n::tr_str(
            "索引写入端尚未就绪（可能正在重试恢复）",
        ))
    }

    fn open_fresh_writer(&self) -> Result<IndexWriter> {
        let mut last_err = None;
        for attempt in 1..=WRITER_OPEN_RETRIES {
            match self.index.writer(WRITER_HEAP_BYTES) {
                Ok(w) => return Ok(w),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < WRITER_OPEN_RETRIES {
                        std::thread::sleep(WRITER_OPEN_RETRY_DELAY);
                    }
                }
            }
        }
        Err(anyhow::Error::new(
            last_err.expect("WRITER_OPEN_RETRIES >= 1"),
        ))
        .context(crate::i18n::tr_str("重新打开索引写入端失败"))
    }

    fn ensure_writer(&mut self) -> Result<()> {
        if self.writer.is_none() {
            self.writer = Some(self.open_fresh_writer()?);
        }
        Ok(())
    }

    /// 返回此写入端服务的索引目录，供对账等内部路径做存储产物自排除。
    pub(crate) fn index_dir(&self) -> &Path {
        &self.index_dir
    }

    /// 处理一批防抖合并后的变更，最后 commit 一次。
    /// commit 失败返回 Err，调用方（run_watch）负责把这批退回队列下轮重试。
    ///
    /// 不需要进度直播的调用方走这个薄封装，回调是空操作——真正的实现和进度
    /// 上报都在 `apply_with_progress`，跟 `rebuild_index`/`rebuild_index_with_progress`
    /// 是同一套"薄封装 + 带进度实现"的分工。
    pub fn apply(&mut self, batch: &[PendingChange]) -> Result<BatchOutcome> {
        self.apply_with_progress(batch, |_| {})
    }

    /// 同 `apply`，多一个进度回调：`PendingOp::UpsertTree` 展开成具体文件后，
    /// 每处理 `PROGRESS_INTERVAL` 个文件就报一次累计处理数和当前文件路径——
    /// 多根索引（里程碑 7）"添加根"操作本质就是对新根整目录做一次 UpsertTree，
    /// 复用这条路径的同时需要把过程直播给前端（设计文档"进度直播复用现有
    /// 整套"）。整批都是单文件变更时（启动对账可能有几万条）按条数计进度，总数已知。
    ///
    /// 撞上杀软扫描瞬时冲突（见 `commit_with_retry` 文档）时整批重做——
    /// `upsert_one`/`delete_exact`/`delete_tree` 全部是"先删后加"或者按 term
    /// 精确删除，同一批重复应用结果不变，重做无害；进度计数在重做时会从头
    /// 重新累计，跟 `rebuild_index_with_progress` 重试时的行为一致。
    pub fn apply_with_progress(
        &mut self,
        batch: &[PendingChange],
        on_progress: impl FnMut(IndexProgress),
    ) -> Result<BatchOutcome> {
        self.apply_inner(batch, None, Limits::default(), on_progress)
            .map(|(outcome, _)| outcome)
    }

    /// 供实时监听循环 `run_watch` 使用：在展开大型目录 `PendingOp::UpsertTree` 期间周期性检查 `cancel`
    /// 信号；若监听收到 `stop`，立即回滚本批尚未提交的中间变更并返回 [`ApplyResult::Cancelled`]，
    /// 避免超大目录遍历把退出请求阻塞数十秒。
    pub(crate) fn apply_cancelable(
        &mut self,
        batch: &[PendingChange],
        cancel: Option<&AtomicBool>,
    ) -> Result<ApplyResult> {
        let limits = Limits {
            stop: cancel,
            ..Limits::default()
        };
        match self.apply_inner(batch, None, limits, |_| {}) {
            Ok((outcome, _)) => Ok(ApplyResult::Committed(outcome)),
            Err(err) if err.downcast_ref::<ApplyCancelledError>().is_some() => {
                let _ = self.reopen_writer();
                Ok(ApplyResult::Cancelled)
            }
            Err(err) => Err(err),
        }
    }

    /// 专供 `roots::add_root_with_progress` 在 `append_root` 落盘前执行新根的目录树 upsert：
    /// 临时把 `new_root` 纳入本次批处理的授权根范围（同时拦截任何逃逸出已注册根与 `new_root` 之外的联接点/软链）。
    pub(crate) fn apply_for_adding_root_with_progress(
        &mut self,
        new_root: &Path,
        on_progress: impl FnMut(IndexProgress),
    ) -> Result<BatchOutcome> {
        let batch = [PendingChange {
            path: new_root.to_path_buf(),
            op: PendingOp::UpsertTree,
        }];
        self.apply_inner(&batch, Some(new_root), Limits::default(), on_progress)
            .map(|(outcome, _)| outcome)
    }

    fn apply_inner(
        &mut self,
        batch: &[PendingChange],
        extra_authorized_root: Option<&Path>,
        limits: Limits,
        mut on_progress: impl FnMut(IndexProgress),
    ) -> Result<(BatchOutcome, usize)> {
        let stopped = || limits.stop.is_some_and(|stop| stop.load(Ordering::Relaxed));
        self.commit_with_retry(|this| {
            if let Some(files) = this
                .not_indexed
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
            {
                // 写入重试时从头再来，上一轮记下的作废。
                files.clear();
            }
            let started = Instant::now();
            let mut done = 0usize;
            let registered = crate::meta::registered_roots(&this.index_dir)?;
            let mut roots = registered
                .iter()
                .map(|root| crate::meta::best_effort_normalize(root))
                .collect::<Vec<_>>();
            if let Some(extra) = extra_authorized_root {
                let extra_norm = crate::meta::best_effort_normalize(extra);
                if !roots
                    .iter()
                    .any(|r| crate::meta::same_root_path(r, &extra_norm))
                {
                    roots.push(extra_norm);
                }
            }
            let root_opts_map = crate::meta::all_root_options(&this.index_dir).unwrap_or_default();
            let rules = std::sync::Arc::new(crate::rules::load_rules(&this.index_dir));
            let root_opts: Vec<(PathBuf, crate::meta::RootOptions)> = roots
                .iter()
                .map(|root| {
                    let opts = root_opts_map
                        .iter()
                        .find(|(k, _)| crate::meta::same_root_path(k, root))
                        .map(|(_, v)| *v)
                        .unwrap_or_default();
                    (root.clone(), opts)
                })
                .collect();
            let context = Arc::new(ReadContext {
                index_dir: this.index_dir.clone(),
                rules: rules.clone(),
                roots: root_opts,
            });
            let mut ignore_matchers = context.ignore_matchers();
            let mut outcome = BatchOutcome::default();
            let mut touched_ocr_queue = false;
            let mut processed = 0usize;
            // 整批都是单文件变更（启动对账）时总数是确定的；含目录展开时事先不知道。
            let total = (!batch
                .iter()
                .any(|change| matches!(change.op, PendingOp::UpsertTree)))
            .then_some(batch.len());
            let unreachable = crate::drives::unreachable_roots(&this.index_dir);
            // 实时监听的批次多半只有一两个文件，不值得查硬盘类型。
            let threads = if batch.len() > 1 || total.is_none() {
                crate::read_ahead::thread_count(&rules, batch.first().map(|c| c.path.as_path()))
            } else {
                1
            };
            let mut reads = context.read_ahead(
                batch.iter().map(|change| {
                    let wanted = change.op == PendingOp::Upsert
                        && !crate::drives::is_under_any(&change.path, &unreachable);
                    (change, wanted.then(|| ReadJob::Event(change.path.clone())))
                }),
                threads,
                limits.stop,
            );
            loop {
                if limits.keep_partial
                    && (1..batch.len()).contains(&done)
                    && limits
                        .max_duration
                        .is_some_and(|max| started.elapsed() >= max)
                {
                    break;
                }
                let (change, prepared) = match reads.next() {
                    None => break,
                    Some(Ok(read)) => read,
                    Some(Err(Stopped)) if limits.keep_partial => break,
                    Some(Err(Stopped)) => return Err(anyhow::Error::new(ApplyCancelledError)),
                };
                if crate::drives::is_under_any(&change.path, &unreachable)
                    || (change.op == PendingOp::RemoveTree
                        && crate::drives::matches_any_root(&change.path, &registered)
                        && crate::reconcile::is_root_accessible(&change.path))
                {
                    // 盘不在，或者拔下后又插回来了：文件并没有被删除。
                    outcome.skipped += 1;
                    done += 1;
                    if total.is_some() {
                        processed += 1;
                    }
                    continue;
                }
                if total.is_some() && processed.is_multiple_of(PROGRESS_INTERVAL) {
                    on_progress(IndexProgress {
                        stage: IndexStage::Indexing,
                        processed,
                        total,
                        path: change.path.clone(),
                    });
                }
                let write = || -> Result<()> {
                    if stopped() {
                        return Err(anyhow::Error::new(ApplyCancelledError));
                    }
                    match change.op {
                        PendingOp::Upsert => {
                            Self::tally_upsert(
                                this.write_prepared(
                                    &change.path,
                                    prepared.expect("上面安排过要读"),
                                    &mut touched_ocr_queue,
                                )?,
                                &mut outcome,
                            );
                        }
                        PendingOp::UpsertTree => {
                            if stopped() {
                                return Err(anyhow::Error::new(ApplyCancelledError));
                            }
                            if crate::cloud::is_symlink_path(&change.path)
                                || crate::secret_guard::is_sensitive_path(&change.path)
                                || crate::storage::is_storage_artifact(
                                    &change.path,
                                    &this.index_dir,
                                )
                                || Self::event_path_is_excluded(
                                    &change.path,
                                    &mut ignore_matchers,
                                    &rules,
                                    true,
                                )
                                || crate::cloud::should_skip_path(&change.path, &rules)
                            {
                                outcome.removed += this.delete_tree(&change.path)?;
                                if OcrQueue::for_index_dir(&this.index_dir)
                                    .cancel_pending_prefix(&change.path)
                                {
                                    touched_ocr_queue = true;
                                }
                                outcome.skipped += 1;
                                return Ok(());
                            }
                            // 先清理 Tantivy 中该目录前缀下的全部旧子文档并取消仍在 pending 的旧子项，
                            // 但刻意保留 OcrQueue::processed 已识别缓存：原子替换目录（rm -rf dir && mv tmp dir）
                            // 后已删除的旧子文件被彻底清除，而未变更的图片仍直接命中 OCR 缓存免重算。
                            this.delete_tree(&change.path)?;
                            if OcrQueue::for_index_dir(&this.index_dir)
                                .cancel_pending_prefix(&change.path)
                            {
                                touched_ocr_queue = true;
                            }
                            let normalized_dir = crate::meta::best_effort_normalize(&change.path);
                            let matched_root = ignore_matchers
                                .iter()
                                .filter(|(r, _, _)| {
                                    crate::meta::path_is_same_or_inside(&normalized_dir, r)
                                })
                                .max_by_key(|(r, _, _)| r.as_os_str().len());
                            let scope_root = matched_root
                                .map(|(r, _, _)| r.as_path())
                                .unwrap_or(change.path.as_path());
                            let scope_opts =
                                matched_root.map(|(_, _, opts)| *opts).unwrap_or_default();
                            let respect_gitignore = scope_opts.effective_respect_gitignore(&rules);
                            // 目录整体新建/移入：真正"这个目录下有哪些文件"的完整 walk
                            // 在这里做（消费侧线程），不在 notify 回调线程里做——大目录
                            // 阻塞秒级会让 OS 的目录变更缓冲溢出丢事件，见
                            // `watch.rs::emit_upsert` 的说明。展开后逐个文件走跟普通
                            // `Upsert` 完全一样的先删后加逻辑。
                            let index_dir = &context.index_dir;
                            let files = crate::indexer::walk_index_files_under_root_with_ignore(
                                &change.path,
                                scope_root,
                                rules.clone(),
                                respect_gitignore,
                            )
                            .filter(|p| !crate::storage::is_storage_artifact(p, index_dir))
                            .map(|file| (file.clone(), Some(ReadJob::File(file, scope_opts))));
                            for read in context.read_ahead(files, threads, limits.stop) {
                                let Ok((file, Some(prepared))) = read else {
                                    return Err(anyhow::Error::new(ApplyCancelledError));
                                };
                                if stopped() {
                                    return Err(anyhow::Error::new(ApplyCancelledError));
                                }
                                Self::tally_upsert(
                                    this.write_prepared(&file, prepared, &mut touched_ocr_queue)?,
                                    &mut outcome,
                                );
                                processed += 1;
                                if processed.is_multiple_of(PROGRESS_INTERVAL) {
                                    on_progress(IndexProgress {
                                        stage: IndexStage::Indexing,
                                        processed,
                                        total: None,
                                        path: file.clone(),
                                    });
                                }
                            }
                        }
                        PendingOp::Remove => {
                            this.delete_exact(&change.path)?;
                            if OcrQueue::for_index_dir(&this.index_dir).remove_path(&change.path) {
                                touched_ocr_queue = true;
                            }
                            outcome.removed += 1;
                        }
                        PendingOp::RemoveTree => {
                            outcome.removed += this.delete_tree(&change.path)?;
                            if OcrQueue::for_index_dir(&this.index_dir).remove_prefix(&change.path)
                            {
                                touched_ocr_queue = true;
                            }
                        }
                        PendingOp::ReplaceTreeWithFile => {
                            outcome.removed += this.delete_tree(&change.path)?;
                            if OcrQueue::for_index_dir(&this.index_dir).remove_prefix(&change.path)
                            {
                                touched_ocr_queue = true;
                            }
                            Self::tally_upsert(
                                this.write_prepared(
                                    &change.path,
                                    context.read_one(&change.path, limits.stop)?,
                                    &mut touched_ocr_queue,
                                )?,
                                &mut outcome,
                            );
                        }
                    }
                    Ok(())
                };
                match write() {
                    Err(err) if limits.keep_partial && err.is::<ApplyCancelledError>() => break,
                    other => other?,
                }
                done += 1;
                if total.is_some() {
                    processed += 1;
                }
            }
            this.ensure_drives_still_there(&unreachable, |root| {
                batch
                    .iter()
                    .any(|change| crate::meta::path_is_same_or_inside(&change.path, root))
            })?;
            if processed > 0 {
                on_progress(IndexProgress {
                    stage: IndexStage::Committing,
                    processed,
                    total,
                    path: PathBuf::new(),
                });
            }
            // 顺序不变量同 `commit_index_tail` 的文档：队列必须先于 commit 落盘，
            // 崩溃后重复识别一张 pending 图片/扫描件 PDF 是幂等无害的，反过来会丢数据。
            let index_dir = this.index_dir.clone();
            commit_index_tail(
                || {
                    if touched_ocr_queue {
                        // 这一批里确实有图片或 PDF 新增/变更可能改动了 OCR 队列内存态，落一次盘——
                        // 纯文本编辑批次不用为这个多写一次文件。
                        OcrQueue::for_index_dir(&index_dir)
                            .save()
                            .context(crate::i18n::tr_str("保存 OCR 队列状态失败"))
                    } else {
                        Ok(())
                    }
                },
                || {
                    this.writer_mut()?
                        .commit()
                        .map(|_| ())
                        .context(crate::i18n::tr_str("增量提交失败"))
                },
            )?;
            Ok((outcome, done))
        })
    }

    /// 写 `batch` 开头的一部分并提交：写满 `max_duration` 或者收到停止信号就收手。
    /// 正在读的文件会被放弃，索引里留着它原来的内容。
    ///
    /// 目录展开到一半被停下时，已经写好的那些照样提交；这一条不算在 [`Part::done`] 里。
    pub(crate) fn apply_part(
        &mut self,
        batch: &[PendingChange],
        max_duration: Option<Duration>,
        stop: Option<&AtomicBool>,
        on_progress: impl FnMut(IndexProgress),
    ) -> Result<Part> {
        let limits = Limits {
            stop,
            keep_partial: true,
            max_duration,
        };
        *self
            .not_indexed
            .get_mut()
            .unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
        let applied = self.apply_inner(batch, None, limits, on_progress);
        let not_indexed = self
            .not_indexed
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        let (outcome, done) = applied?;
        Ok(Part {
            outcome,
            done,
            not_indexed,
        })
    }

    /// 提交前再核对一次：处理途中有盘断开（开始时不在 `known_missing` 里），就丢弃这一批
    /// 已暂存的写入并报错。
    fn ensure_drives_still_there(
        &mut self,
        known_missing: &[PathBuf],
        touched: impl Fn(&Path) -> bool,
    ) -> Result<()> {
        let lost = crate::drives::unreachable_roots(&self.index_dir)
            .into_iter()
            .find(|root| !crate::drives::matches_any_root(root, known_missing) && touched(root));
        if let Some(root) = lost {
            self.reopen_writer()?;
            return Err(crate::drives::drive_lost(&root));
        }
        Ok(())
    }

    /// 把整个根目录下的文档改到新路径（盘符变了）。只用索引里已有的内容，不读文件，也不
    /// 重新识别图片。全部改动一次提交，返回改动的文档数。
    pub(crate) fn move_roots(&mut self, moves: &[crate::drives::RootMove]) -> Result<usize> {
        let queue = OcrQueue::for_index_dir(&self.index_dir);
        queue.move_roots(moves);
        self.commit_with_retry(|this| {
            let searcher = this
                .index
                .reader_builder()
                .reload_policy(ReloadPolicy::Manual)
                .try_into()?
                .searcher();
            let mut found = Vec::new();
            for m in moves {
                let old = crate::searcher::build_path_tree_query(this.fields.path, &m.from);
                let docs = searcher.search(&old, &DocSetCollector)?;
                this.writer_ref()?.delete_query(old)?;
                if !docs.is_empty() {
                    // 上次改到一半时旧路径下已经空了，那时新路径下的文档不能删。
                    let new = crate::searcher::build_path_tree_query(this.fields.path, &m.to);
                    this.writer_ref()?.delete_query(new)?;
                }
                found.extend(docs);
            }
            found.sort_unstable();
            for address in &found {
                let stored: TantivyDocument = searcher.doc(*address)?;
                let path = stored.get_first(this.fields.path).and_then(|v| v.as_str());
                if let Some(path) = path.and_then(|p| crate::drives::rebase(Path::new(p), moves)) {
                    this.writer_ref()?
                        .add_document(crate::indexer::relocated_document(
                            &this.fields,
                            &stored,
                            &path,
                        ))?;
                }
            }
            commit_index_tail(
                || queue.save(),
                || {
                    this.writer_mut()?
                        .commit()
                        .map(|_| ())
                        .context(crate::i18n::tr_str("更新盘符失败"))
                },
            )?;
            Ok(found.len())
        })
    }

    /// 单个文件的先删后加，返回建文档结果（收录 / 跳过 / 因体积超限跳过），并在
    /// 遇到图片或 PDF 时把 `touched_ocr_queue` 置位——调用方据此决定要不要把 OCR 队列落盘。
    ///
    /// 总是先删旧的再加新的，天然幂等：同一 path 无论之前有没有、内容变没变，
    /// 结果都是"索引里恰好有这一篇的最新版本"。
    fn write_prepared(
        &self,
        path: &Path,
        prepared: Prepared,
        touched_ocr_queue: &mut bool,
    ) -> Result<AddOutcome> {
        self.delete_exact(path)?;
        let (read, ocr_enabled, no_text) = match prepared {
            Prepared::Excluded => {
                if OcrQueue::for_index_dir(&self.index_dir).remove_path(path) {
                    *touched_ocr_queue = true;
                }
                return Ok(AddOutcome::Skipped);
            }
            Prepared::NotDownloaded => return Ok(AddOutcome::Skipped),
            Prepared::File {
                read,
                ocr_enabled,
                no_text,
            } => (read, ocr_enabled, no_text),
        };
        if (is_image(path) || is_pdf(path))
            && (ocr_enabled || OcrQueue::for_index_dir(&self.index_dir).cancel_pending(path))
        {
            *touched_ocr_queue = true;
        }
        let outcome = read.write(self.writer_ref()?, &self.fields, path, &self.index_dir)?;
        if !matches!(outcome, AddOutcome::Indexed)
            && let Some(files) = &mut *self.not_indexed.lock().unwrap_or_else(|e| e.into_inner())
        {
            files.push(NotIndexed {
                path: path.to_path_buf(),
                no_text,
            });
        }
        Ok(outcome)
    }

    fn event_path_is_excluded(
        path: &Path,
        ignore_matchers: &mut [RootMatcher],
        rules: &crate::IndexRules,
        path_is_dir: bool,
    ) -> bool {
        if crate::secret_guard::is_sensitive_path(path) || crate::cloud::is_symlink_path(path) {
            return true;
        }
        let normalized_path = crate::meta::best_effort_normalize(path);
        let canon_opt = if !crate::cloud::is_cloud_placeholder_path(path) {
            path.canonicalize().ok()
        } else {
            None
        };
        if let Some(ref canon) = canon_opt {
            if crate::secret_guard::is_sensitive_path(canon) {
                return true;
            }
            if !ignore_matchers.is_empty()
                && !ignore_matchers
                    .iter()
                    .any(|(root, _, _)| crate::meta::path_is_same_or_inside(canon, root))
            {
                return true;
            }
        }
        // RED-WATCH-03：当已注册 roots 非空时，不落在任何一个已注册 root 内部的事件路径一律排除！
        if !ignore_matchers.is_empty()
            && !ignore_matchers
                .iter()
                .any(|(root, _, _)| crate::meta::path_is_same_or_inside(&normalized_path, root))
        {
            return true;
        }
        ignore_matchers.iter_mut().any(|(root, matcher, _)| {
            let root = root.as_path();
            if !crate::meta::path_is_same_or_inside(&normalized_path, root) {
                return false;
            }
            let dir_excluded = if path_is_dir {
                rules.dir_under_excluded_dir(&normalized_path, root)
            } else {
                rules.path_under_excluded_dir(&normalized_path, root)
            };
            dir_excluded || matcher.is_ignored(&normalized_path, path_is_dir)
        })
    }

    /// 把一次 [`upsert_one`](Self::upsert_one) 的结果累加进 [`BatchOutcome`]：
    /// 监听/对账这条路径不区分超限，超限（无可索引文本）跟其它跳过一样只计一次
    /// skip（先删的动作照常已经生效）。
    fn tally_upsert(outcome_kind: AddOutcome, outcome: &mut BatchOutcome) {
        match outcome_kind {
            AddOutcome::Indexed => outcome.upserted += 1,
            AddOutcome::Skipped | AddOutcome::SkippedOversize => outcome.skipped += 1,
        }
    }

    /// 增量补扫单个新根（[`crate::index_root_incremental`]）用：把一批已经按卷能力
    /// 探测枚举好（NTFS + 管理员权限走 MFT 快速枚举，拿不到退回 walkdir）、且已按
    /// active rules 的排除目录过滤的文件，逐个先删后加进现有索引，末尾只 commit
    /// 一次；图片在 upsert 过程中照常入 OCR 队列。返回
    /// `(收录, 跳过, 其中因体积超限跳过)` 三个计数，口径跟全量重建的
    /// [`crate::IndexStats`] 完全一致（超限既计入总跳过、也单列一份明细），并每处理
    /// `PROGRESS_INTERVAL` 个文件（收录 + 跳过一起算）回调一次累计进度。
    ///
    /// 跟 [`apply`](Self::apply) 的 `UpsertTree` 分支的区别只在"文件清单从哪来"：
    /// 这里的清单由调用方用跟全量重建同一套卷能力探测预先枚举好（可能走 MFT
    /// 快车道）传进来，而 `UpsertTree` 固定用 walkdir 在消费侧现走。逐文件落进
    /// 索引、幂等（先删后加）的逻辑两者共用同一个 [`upsert_one`](Self::upsert_one)。
    ///
    /// 撞上杀软扫描瞬时冲突时整批重做（同 [`apply_with_progress`](Self::apply_with_progress)），
    /// `upsert_one` 全是先删后加，重做无害；进度计数在重做时从头重新累计。
    /// 增量补扫单个新根专用：在重试块开头用一次 `delete_tree(root)` 代替数万次逐文件
    /// `delete_exact`，并跳过已经在 `collect_index_files` 阶段排除过的存储产物检查。
    pub(crate) fn upsert_root_files_with_options_and_progress(
        &mut self,
        root: &Path,
        files: &[PathBuf],
        opts: crate::meta::RootOptions,
        mut on_progress: impl FnMut(IndexProgress),
    ) -> Result<(usize, usize, usize)> {
        let ocr_enabled = opts.effective_ocr_enabled();
        self.commit_with_retry(|this| {
            let rules = Arc::new(crate::rules::load_rules(&this.index_dir));
            let check_storage = this.storage_filter.overlaps_root(root);
            this.delete_tree(root)?;
            let mut indexed = 0usize;
            let mut skipped = 0usize;
            let mut skipped_oversize = 0usize;
            let mut touched_ocr_queue = false;
            let total = files.len();
            on_progress(IndexProgress {
                stage: IndexStage::Indexing,
                processed: 0,
                total: Some(total),
                path: files.first().cloned().unwrap_or_default(),
            });
            let is_artifact = |path: &Path| check_storage && this.storage_filter.is_artifact(path);
            let wanted = files
                .iter()
                .filter(|path| !is_artifact(path))
                .map(|path| (path.clone(), opts))
                .collect();
            let threads = crate::read_ahead::thread_count(&rules, [root]);
            let mut reads = read_files(wanted, &this.index_dir, &rules, threads);
            for (i, path) in files.iter().enumerate() {
                if is_artifact(path) {
                    skipped += 1;
                } else {
                    if (is_image(path) || is_pdf(path))
                        && (ocr_enabled
                            || OcrQueue::for_index_dir(&this.index_dir).cancel_pending(path))
                    {
                        touched_ocr_queue = true;
                    }
                    let Some(Ok((_, Some(read)))) = reads.next() else {
                        unreachable!("没有停止信号，每个文件都会读");
                    };
                    match read.write(this.writer_ref()?, &this.fields, path, &this.index_dir)? {
                        AddOutcome::Indexed => indexed += 1,
                        AddOutcome::Skipped => skipped += 1,
                        AddOutcome::SkippedOversize => {
                            skipped += 1;
                            skipped_oversize += 1;
                        }
                    }
                }
                let processed = i + 1;
                if processed.is_multiple_of(PROGRESS_INTERVAL) || processed == total {
                    on_progress(IndexProgress {
                        stage: IndexStage::Indexing,
                        processed,
                        total: Some(total),
                        path: path.clone(),
                    });
                }
            }
            if !crate::reconcile::is_root_accessible(root) {
                this.reopen_writer()?;
                return Err(crate::drives::drive_lost(root));
            }
            on_progress(IndexProgress {
                stage: IndexStage::Committing,
                processed: total,
                total: Some(total),
                path: PathBuf::new(),
            });
            let index_dir = this.index_dir.clone();
            commit_index_tail(
                || {
                    if touched_ocr_queue {
                        OcrQueue::for_index_dir(&index_dir)
                            .save()
                            .context(crate::i18n::tr_str("保存 OCR 队列状态失败"))
                    } else {
                        Ok(())
                    }
                },
                || {
                    this.writer_mut()?
                        .commit()
                        .map(|_| ())
                        .context(crate::i18n::tr_str("增量补扫提交失败"))
                },
            )?;
            Ok((indexed, skipped, skipped_oversize))
        })
    }

    /// OCR worker 写回一批图片或扫描件 PDF 的最终识别结果：每篇先删旧文档、写入新内容
    /// （`.pdf` 保持 `kind = "text"`，图片保持 `kind = "image"`），整批
    /// 攒完只 commit 一次。批量提交（而不是曾经的"每识别完一张就单独 commit
    /// 一次"）是 v0.6.1 的修复：15k 张图片对应 15k 次重量级 tantivy commit（每次
    /// 都重写段元文件、可能触发合并）会把磁盘 IO 打爆，现场表现为窗口唤起卡顿、
    /// 进程在高频建删文件时更容易撞上杀软实时扫描而崩溃。批次大小/时间窗口由
    /// 调用方（`ocr_worker.rs`）控制，这里只管"给一批、提交一批"。
    ///
    /// 空批直接返回 Ok(空列表)，不做任何写入端操作。
    ///
    /// 持有 `IndexUpdater` 锁期间逐条复验磁盘 `(mtime, size)` 与最新根目录/排除规则（RED-OCR-04），
    /// 防止后台异步 OCR 耗时期间文件已被删除、覆盖为新版内容或所在根目录已被移除/关闭 OCR 时发生
    /// TOCTOU 盲写复活。返回本次实际通过核验并写入提交的条目下标集合。
    pub(crate) fn stage_and_commit_ocr_batch(
        &mut self,
        items: &[(PathBuf, i64, u64, String)],
    ) -> Result<Vec<usize>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        self.commit_with_retry(|this| {
            let rules = crate::rules::load_rules(&this.index_dir);
            let meta_opt = match crate::meta::inspect_index_meta(&this.index_dir)? {
                crate::meta::IndexMetaState::Missing => None,
                crate::meta::IndexMetaState::NeedsRebuild => return Ok(Vec::new()),
                crate::meta::IndexMetaState::Valid(_) => {
                    Some(crate::meta::ensure_schema_version(&this.index_dir)?)
                }
            };
            let mut ignore_matchers: Vec<RootMatcher> = match meta_opt.as_ref() {
                Some(meta) => meta
                    .roots
                    .iter()
                    .map(|root| {
                        let norm = crate::meta::best_effort_normalize(root);
                        let opts = meta.options_for_root(&norm);
                        let matcher = crate::ignore_rules::IgnoreMatcher::with_global_patterns(
                            &norm,
                            opts.effective_respect_gitignore(&rules),
                            &rules.ignore_patterns,
                        );
                        (norm, matcher, opts)
                    })
                    .collect(),
                None => Vec::new(),
            };

            let mut applied = Vec::with_capacity(items.len());
            {
                let writer = this.writer_ref()?;
                for (idx, (path, mtime, size, content)) in items.iter().enumerate() {
                    if *size == 0
                        || crate::cloud::is_symlink_path(path)
                        || crate::secret_guard::is_sensitive_path(path)
                        || crate::storage::is_storage_artifact(path, &this.index_dir)
                        || crate::cloud::should_skip_path(path, &rules)
                        || rules.is_path_ext_excluded(path)
                    {
                        continue;
                    }
                    if meta_opt.is_some() {
                        if ignore_matchers.is_empty() {
                            continue;
                        }
                        let normalized = crate::meta::best_effort_normalize(path);
                        let matched_ocr_enabled = ignore_matchers
                            .iter()
                            .filter(|(root, _, _)| {
                                crate::meta::path_is_same_or_inside(&normalized, root)
                            })
                            .max_by_key(|(root, _, _)| root.as_os_str().len())
                            .map(|(_, _, opts)| opts.effective_ocr_enabled());
                        if matched_ocr_enabled != Some(true) {
                            continue;
                        }
                        if Self::event_path_is_excluded(path, &mut ignore_matchers, &rules, false) {
                            continue;
                        }
                    }
                    if let Ok(canon) = path.canonicalize()
                        && (crate::secret_guard::is_sensitive_path(&canon)
                            || crate::storage::is_storage_artifact(&canon, &this.index_dir))
                    {
                        continue;
                    }
                    if crate::indexer::file_stat(path) != Some((*mtime, *size)) {
                        continue;
                    }
                    this.delete_exact(path)?;
                    add_ocr_document_with_content(
                        writer,
                        &this.fields,
                        path,
                        *mtime,
                        *size,
                        content,
                    )?;
                    applied.push(idx);
                }
            }
            if !applied.is_empty() {
                this.writer_mut()?
                    .commit()
                    .context(crate::i18n::tr_str("OCR 批量结果提交失败"))?;
            }
            Ok(applied)
        })
    }

    /// 在长驻写入端上执行一次"写入 + commit"，撞上杀软扫描瞬时冲突（判据见
    /// `indexer::is_transient_writer_killed`，跟全量重建共用同一套探测逻辑）
    /// 时重开一个新 `IndexWriter` 再整次重做。`op` 每次重试都会被完整重新
    /// 调用一遍——调用方（`apply`/`stage_and_commit_ocr_batch`）内部全是
    /// "先删后加"或者按 term 精确删除，重复调用结果不变，天然满足这个前提。
    fn commit_with_retry<T>(&mut self, mut op: impl FnMut(&mut Self) -> Result<T>) -> Result<T> {
        let mut delay = WRITER_RETRY_BASE_DELAY;
        for attempt in 1..=WRITER_RETRIES {
            self.ensure_writer()?;
            match op(self) {
                Ok(value) => return Ok(value),
                Err(err) if attempt < WRITER_RETRIES && is_transient_writer_killed(&err) => {
                    crate::diag::log_warn(
                        "updater",
                        tr!(
                            "索引写入端撞上瞬时的杀软扫描冲突（第 {attempt}/{WRITER_RETRIES} 次，等待 {delay:?} 后重开写入端重试）: {err:#}"
                        ),
                    );
                    std::thread::sleep(delay);
                    self.reopen_writer()?;
                    delay = (delay * 2).min(WRITER_RETRY_MAX_DELAY);
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!("循环要么在 Ok 分支返回，要么在最后一次尝试的 Err 分支返回")
    }

    /// 丢弃当前（已被 tantivy 判定"已死"或撞上冲突的）`IndexWriter` 里未提交的部分，
    /// 换一个新的写入端接着用，并尽力清理上次异常中断残留的孤儿段/del 文件。
    ///
    /// 优先用 tantivy 内置的 `IndexWriter::rollback()` 原地移交写锁避免 `LockBusy`；
    /// 一旦 `rollback()` 失败，立即 `drop` 掉旧写入端（`self.writer` 置为 `None`）
    /// 绝不保留“失锁半吊子 writer”（防止下次再调 `rollback()` 触发 tantivy panic），
    /// 然后短暂重试 `index.writer(...)` 重新获取写锁。
    fn reopen_writer(&mut self) -> Result<()> {
        if let Some(mut old_writer) = self.writer.take() {
            match old_writer.rollback() {
                Ok(_) => {
                    self.writer = Some(old_writer);
                }
                Err(rb_err) => {
                    drop(old_writer);
                    crate::diag::log_warn(
                        "updater",
                        tr!("旧写入端 rollback 失败，已丢弃并改用重开恢复: {rb_err:#}"),
                    );
                    std::thread::sleep(WRITER_OPEN_RETRY_DELAY);
                    self.writer = Some(self.open_fresh_writer()?);
                }
            }
        } else {
            self.writer = Some(self.open_fresh_writer()?);
        }

        if let Some(writer) = self.writer.as_ref()
            && let Err(gc_err) = writer.garbage_collect_files().wait()
        {
            crate::diag::log_warn(
                "updater",
                tr!("重开写入端后清理残留段文件失败（继续重试）: {gc_err:#}"),
            );
        }
        Ok(())
    }

    /// 内部索引句柄，供启动对账枚举当前所有文档时开只读 reader 用。
    /// 对账和实时更新共用同一个 updater、同一个 index，避免开第二个 writer。
    pub(crate) fn index(&self) -> &Index {
        &self.index
    }

    /// 按精确 path 删一篇文档（在 Windows 下同时清理不同大小写或有无 `\\?\` 前缀的历史幽灵记录）。
    fn delete_exact(&self, path: &Path) -> Result<()> {
        let writer = self.writer_ref()?;
        let term = Term::from_field_text(self.fields.path, &path.to_string_lossy());
        writer.delete_term(term);
        let query = crate::searcher::build_path_exact_query(self.fields.path, path);
        writer.delete_query(query)?;
        Ok(())
    }

    /// 删除一个路径及其整棵子树（兼容 Windows 大小写与 `\\?\` 前缀差异，强制分隔符边界不误伤同前缀兄弟目录）。
    fn delete_tree(&self, path: &Path) -> Result<usize> {
        let query = crate::searcher::build_path_tree_query(self.fields.path, path);
        let reader: IndexReader = self
            .index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()?;
        let searcher = reader.searcher();
        let count = searcher.search(&query, &Count)?;
        self.writer_ref()?.delete_query(query)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{PendingChange, PendingOp};
    use crate::indexer::rebuild_index;

    /// `reopen_writer` 曾经用"新开一个 `IndexWriter`、让旧的在赋值时自然 drop"
    /// 的写法，实测无论 writer 是否真的"已死"，只要它还没被 drop 就还攥着写锁
    /// 文件——`Index::writer` 用的是非阻塞锁，抢不到当场返回 `LockBusy`，不重试。
    /// 这个用例不需要管理员权限、不依赖杀软/CI 环境的偶发时机，一个健康存活的
    /// writer 就能稳定复现那个构造性死锁，用来钉死回归。
    #[test]
    fn reopen_writer_succeeds_and_stays_usable() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target = tempfile::tempdir()?;
        std::fs::write(target.path().join("seed.md"), "种子内容 seedmarker")?;
        rebuild_index(index_dir.path(), target.path())?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        updater.reopen_writer()?;

        // 重开后的写入端不能只是"没报错"，还得真的能干活：跑一次完整的
        // 增量写入 + commit，确认不是停在半死状态。
        let added = target.path().join("added.md");
        std::fs::write(&added, "新增内容 freshmarker")?;
        let batch = vec![PendingChange {
            path: added.clone(),
            op: PendingOp::Upsert,
        }];
        let outcome = updater.apply(&batch)?;
        assert_eq!(
            outcome.upserted, 1,
            "重开后的写入端应能正常完成一次增量提交"
        );
        Ok(())
    }

    /// 几个线程同时读，写进索引的东西要跟逐个读完全一样。
    #[test]
    fn reading_in_parallel_gives_the_same_index() -> Result<()> {
        let root = tempfile::Builder::new()
            .prefix("dowse-parallel-")
            .tempdir()?;
        for i in 0..200 {
            let dir = root.path().join(format!("d{}", i % 9));
            std::fs::create_dir_all(&dir)?;
            let (name, text) = match i % 10 {
                7 => (format!("f{i}.exe"), "not indexed".to_string()),
                8 => (format!("f{i}.txt"), String::new()),
                _ => (
                    format!("f{i}.md"),
                    format!("marker{i} {}", "x ".repeat(i * 50)),
                ),
            };
            std::fs::write(dir.join(name), text)?;
        }
        let contents = |index_dir: &Path| -> Result<Vec<String>> {
            let searcher = crate::Searcher::open(index_dir)?;
            let mut found = Vec::new();
            for i in 0..200 {
                for hit in searcher.search(&format!("marker{i}"), 300)? {
                    found.push(format!("{i} {} {}", hit.path, hit.snippet));
                }
            }
            found.sort();
            Ok(found)
        };
        let mut results = Vec::new();
        for read_threads in [1, 8] {
            let index_dir = tempfile::tempdir()?;
            let rules = crate::IndexRules {
                read_threads,
                ..crate::IndexRules::default()
            };
            crate::rules::save_rules(index_dir.path(), &rules)?;
            let stats = rebuild_index(index_dir.path(), root.path())?;
            let rebuilt = contents(index_dir.path())?;
            let outcome = IndexUpdater::open(index_dir.path())?.apply(&[PendingChange {
                path: root.path().canonicalize()?,
                op: PendingOp::UpsertTree,
            }])?;
            assert_eq!((stats.indexed, outcome.upserted), (160, 160));
            results.push((
                stats.skipped,
                outcome.skipped,
                rebuilt,
                contents(index_dir.path())?,
            ));
        }
        assert!(results[0].2.len() >= 160);
        assert!(results[0] == results[1]);
        Ok(())
    }

    /// 读到一半被放弃的文件，索引里要留着原来的内容。
    #[test]
    fn an_abandoned_file_keeps_its_old_text() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-abandon-")
            .tempdir()?;
        let file = root.path().join("note.md");
        std::fs::write(&file, "oldmarker")?;
        crate::rebuild_index(index_dir.path(), root.path())?;
        let file = file.canonicalize()?;
        std::fs::write(&file, "newmarker")?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let change = PendingChange {
            path: file,
            op: PendingOp::Upsert,
        };
        let part = updater.apply_part(&[change], None, Some(&AtomicBool::new(true)), |_| {})?;
        assert_eq!(part.done, 0);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("oldmarker", 10)?.len(), 1);
        assert!(searcher.search("newmarker", 10)?.is_empty());
        Ok(())
    }

    /// 放弃一批时，正在读的文件在索引里要留着原来的内容。
    #[test]
    fn a_cancelled_batch_keeps_the_old_text() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-cancel-").tempdir()?;
        let file = root.path().join("note.md");
        std::fs::write(&file, "oldmarker")?;
        rebuild_index(index_dir.path(), root.path())?;
        std::fs::write(&file, "newmarker")?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let change = PendingChange {
            path: file.canonicalize()?,
            op: PendingOp::Upsert,
        };
        let cancelled = updater.apply_cancelable(&[change], Some(&AtomicBool::new(true)))?;
        assert!(matches!(cancelled, ApplyResult::Cancelled));
        updater.writer_mut()?.commit()?;

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("oldmarker", 10)?.len(), 1);
        assert!(searcher.search("newmarker", 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn events_under_excluded_dir_are_skipped() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("seed.md"), "seed")?;
        rebuild_index(index_dir.path(), root.path())?;

        let excluded = root.path().join("target");
        std::fs::create_dir(&excluded)?;
        let generated = excluded.join("generated.rs");
        std::fs::write(&generated, "forbiddenmarker")?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let outcome = updater.apply(&[
            PendingChange {
                path: excluded.canonicalize()?,
                op: PendingOp::UpsertTree,
            },
            PendingChange {
                path: generated.canonicalize()?,
                op: PendingOp::Upsert,
            },
        ])?;
        assert_eq!(outcome.upserted, 0);
        assert_eq!(outcome.skipped, 2);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert!(searcher.search("forbiddenmarker", 10)?.is_empty());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn cloud_placeholder_dehydration_and_rehydration_sync_incrementally() -> Result<()> {
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW,
        };
        use windows::core::HSTRING;

        let index_dir = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        let doc = root.path().join("synced.md");
        std::fs::write(&doc, "cloud_live_sync_token")?;
        rebuild_index(index_dir.path(), root.path())?;

        // 初始为本地文件，应可搜到。
        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.search("cloud_live_sync_token", 10)?.len(), 1);
        }

        // 模拟用户在云盘点击"释放空间"（文件被置为 OFFLINE 占位符）后收到监听事件：
        // 不读取内容、并从索引里移除过期条目。
        unsafe {
            SetFileAttributesW(&HSTRING::from(doc.as_os_str()), FILE_ATTRIBUTE_OFFLINE)?;
        }
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let outcome = updater.apply(&[PendingChange {
            path: doc.clone(),
            op: PendingOp::Upsert,
        }])?;
        assert_eq!(outcome.upserted, 0);
        assert_eq!(outcome.skipped, 1);
        drop(updater);

        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert!(
                searcher.search("cloud_live_sync_token", 10)?.is_empty(),
                "释放空间变为云端占位后应从索引中移除，避免后续触发下载"
            );
        }

        // 模拟用户把该文件重新下载到本地（清除 OFFLINE 属性）：监听事件自动补回索引。
        unsafe {
            SetFileAttributesW(&HSTRING::from(doc.as_os_str()), FILE_ATTRIBUTE_NORMAL)?;
        }
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let outcome = updater.apply(&[PendingChange {
            path: doc.clone(),
            op: PendingOp::Upsert,
        }])?;
        assert_eq!(outcome.upserted, 1);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("cloud_live_sync_token", 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn live_apply_skips_ignored_and_excluded_ext_and_purges_stale_entries() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-upd-ig-").tempdir()?;
        let kept = root.path().join("kept.md");
        let csv_file = root.path().join("dump.csv");
        let ignored_file = root.path().join("temp.txt");
        std::fs::write(&kept, "updater_kept_marker")?;
        std::fs::write(&csv_file, "updater_csv_marker")?;
        std::fs::write(&ignored_file, "updater_ignored_marker")?;

        rebuild_index(index_dir.path(), root.path())?;
        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.search("updater_csv_marker", 10)?.len(), 1);
            assert_eq!(searcher.search("updater_ignored_marker", 10)?.len(), 1);
        }

        // 收紧规则并添加 .dowseignore，随后收到变更事件时应跳过并清掉旧索引条目。
        crate::rules::save_rules(
            index_dir.path(),
            &crate::rules::IndexRules {
                exclude_exts: vec!["csv".into()],
                ..crate::rules::IndexRules::default()
            },
        )?;
        std::fs::write(root.path().join(".dowseignore"), "temp.txt\n")?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let outcome = updater.apply(&[
            PendingChange {
                path: csv_file,
                op: PendingOp::Upsert,
            },
            PendingChange {
                path: ignored_file,
                op: PendingOp::Upsert,
            },
        ])?;
        assert_eq!(outcome.upserted, 0);
        assert_eq!(outcome.skipped, 2);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("updater_kept_marker", 10)?.len(), 1);
        assert!(searcher.search("updater_csv_marker", 10)?.is_empty());
        assert!(searcher.search("updater_ignored_marker", 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn reopen_writer_recovers_when_writer_slot_is_empty() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target = tempfile::tempdir()?;
        std::fs::write(target.path().join("seed.md"), "seedmarker")?;
        rebuild_index(index_dir.path(), target.path())?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        // 模拟 rollback 失败后已丢弃失锁旧 writer 的空槽位状态。
        updater.writer = None;
        updater.reopen_writer()?;

        let added = target.path().join("recovered.md");
        std::fs::write(&added, "recoveredmarker")?;
        let outcome = updater.apply(&[PendingChange {
            path: added,
            op: PendingOp::Upsert,
        }])?;
        assert_eq!(outcome.upserted, 1);
        Ok(())
    }

    #[test]
    fn transient_writer_error_detector_matches_file_already_exists() {
        let err = anyhow::Error::new(tantivy::TantivyError::OpenWriteError(
            tantivy::directory::error::OpenWriteError::FileAlreadyExists(PathBuf::from(
                "bc282482409f4af3b2074b4fd8ce5829.10.del",
            )),
        ));
        assert!(is_transient_writer_killed(&err));
    }

    #[test]
    fn blocks_out_of_root_events_and_junction_escapes_and_reclaims_ocr_cache_on_remove()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-sec-root-")
            .tempdir()?;
        let outside = tempfile::Builder::new()
            .prefix("dowse-outside-")
            .tempdir()?;
        std::fs::write(root.path().join("legit.md"), "legit_inside_root")?;
        let outside_file = outside.path().join("outside_secret.md");
        std::fs::write(&outside_file, "outside_forbidden_leak_token")?;
        let img = root.path().join("album").join("shot.png");
        std::fs::create_dir_all(img.parent().unwrap())?;
        std::fs::write(&img, b"fake-png")?;

        rebuild_index(index_dir.path(), root.path())?;
        let img_canon = img.canonicalize()?;
        let (mtime, size) = crate::indexer::file_stat(&img_canon).unwrap();
        let queue = OcrQueue::for_index_dir(index_dir.path());
        queue.mark_processed(img_canon.clone(), mtime, size, "album_ocr_text".to_string());
        queue.save()?;

        let mut updater = IndexUpdater::open(index_dir.path())?;

        // 1) 根外单文件与目录事件必须被 event_path_is_excluded 拦截（RED-WATCH-03）。
        let out_res = updater.apply(&[
            PendingChange {
                path: outside_file.clone(),
                op: PendingOp::Upsert,
            },
            PendingChange {
                path: outside.path().to_path_buf(),
                op: PendingOp::UpsertTree,
            },
        ])?;
        assert_eq!(out_res.upserted, 0);
        assert_eq!(out_res.skipped, 2);

        // 2) Windows 目录联接点（mklink /J）逃逸出已注册根之外：无论是 UpsertTree 还是其内部子文件 Upsert 均必须拦截！
        #[cfg(windows)]
        {
            let junc = root.path().join("escape_junction");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junc)
                .arg(outside.path())
                .output()?;
            assert!(status.status.success());
            let junc_file = junc.join("outside_secret.md");
            let junc_res = updater.apply(&[
                PendingChange {
                    path: junc.clone(),
                    op: PendingOp::UpsertTree,
                },
                PendingChange {
                    path: junc_file,
                    op: PendingOp::Upsert,
                },
            ])?;
            assert_eq!(junc_res.upserted, 0);
        }

        // 3) RemoveTree 应同步回收 OcrQueue::processed 与 pending 中的子树条目（RED-IDX-08.1/2）。
        let rm_res = updater.apply(&[PendingChange {
            path: root.path().join("album"),
            op: PendingOp::RemoveTree,
        }])?;
        assert_eq!(rm_res.removed, 1);
        assert!(
            queue.cached_content(&img_canon, mtime, size).is_none(),
            "RemoveTree 应同步清理 OcrQueue::processed 子树缓存"
        );
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("legit_inside_root", 10)?.len(), 1);
        assert!(
            searcher
                .search("outside_forbidden_leak_token", 10)?
                .is_empty()
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_case_only_file_and_root_rename_leaves_zero_ghost_duplicates() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let index_dir = sandbox.path().join("index");
        let root_upper = sandbox.path().join("MyApp");
        std::fs::create_dir_all(&root_upper)?;
        let file_upper = root_upper.join("Readme.md");
        std::fs::write(&file_upper, "case_rename_unique_token_v1")?;

        rebuild_index(&index_dir, &root_upper)?;

        // 1) 单文件仅改大小写（Readme.md -> readme.md）后增量 Upsert：不得留下双份幽灵记录。
        let file_tmp = root_upper.join("readme_tmp.md");
        let file_lower = root_upper.join("readme.md");
        std::fs::rename(&file_upper, &file_tmp)?;
        std::fs::rename(&file_tmp, &file_lower)?;
        std::fs::write(&file_lower, "case_rename_unique_token_v2")?;

        let mut updater = IndexUpdater::open(&index_dir)?;
        let outcome = updater.apply(&[PendingChange {
            path: file_lower.canonicalize()?,
            op: PendingOp::Upsert,
        }])?;
        assert_eq!(outcome.upserted, 1);
        drop(updater);

        {
            let searcher = crate::Searcher::open(&index_dir)?;
            assert_eq!(searcher.num_docs(), 1, "单文件改大小写不得产生幽灵重复记录");
            assert_eq!(searcher.search("case_rename_unique_token_v1", 10)?.len(), 0);
            assert_eq!(searcher.search("case_rename_unique_token_v2", 10)?.len(), 1);
        }

        // 2) 根目录仅改大小写（MyApp -> myapp）后 rebuild_root：旧大小写前缀文档必须被干净替换，不留双份！
        let root_tmp = sandbox.path().join("myapp_tmp");
        let root_lower = sandbox.path().join("myapp");
        std::fs::rename(&root_upper, &root_tmp)?;
        std::fs::rename(&root_tmp, &root_lower)?;

        let mut updater = IndexUpdater::open(&index_dir)?;
        let rb_stats = crate::rebuild_root(&index_dir, &root_lower, &mut updater)?;
        assert_eq!(rb_stats.indexed, 1);
        drop(updater);

        let searcher = crate::Searcher::open(&index_dir)?;
        assert_eq!(
            searcher.num_docs(),
            1,
            "根目录改大小写重建后总文档数必须仍为 1"
        );
        assert_eq!(searcher.count_under(&root_lower)?, 1);
        assert_eq!(searcher.count_under(&root_upper)?, 1);
        assert_eq!(
            crate::registered_roots(&index_dir)?,
            vec![root_lower.canonicalize()?]
        );
        Ok(())
    }

    #[test]
    fn stage_and_commit_ocr_batch_verifies_disk_stat_and_root_rules_against_toctou() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root_a = tempfile::Builder::new().prefix("dowse-ocr-a-").tempdir()?;
        let root_b = tempfile::Builder::new().prefix("dowse-ocr-b-").tempdir()?;
        let outside = tempfile::Builder::new()
            .prefix("dowse-ocr-out-")
            .tempdir()?;

        let valid_img = root_a.path().join("valid.png");
        let deleted_img = root_a.path().join("deleted.png");
        let replaced_txt_pdf = root_a.path().join("replaced.md");
        let disabled_root_img = root_b.path().join("disabled.png");
        let outside_img = outside.path().join("outside.png");

        std::fs::write(&valid_img, b"valid-image-v1")?;
        std::fs::write(&deleted_img, b"deleted-image-v1")?;
        std::fs::write(&replaced_txt_pdf, "fresh_native_doc_token_v2")?;
        std::fs::write(&disabled_root_img, b"disabled-root-image")?;
        std::fs::write(&outside_img, b"outside-root-image")?;

        rebuild_index(index_dir.path(), root_a.path())?;
        let mut updater = IndexUpdater::open(index_dir.path())?;
        crate::add_root(index_dir.path(), root_b.path(), &mut updater)?;

        let valid_canon = valid_img.canonicalize()?;
        let deleted_canon = deleted_img.canonicalize()?;
        let replaced_canon = replaced_txt_pdf.canonicalize()?;
        let disabled_canon = disabled_root_img.canonicalize()?;
        let outside_canon = outside_img.canonicalize()?;

        let (valid_mtime, valid_size) = crate::indexer::file_stat(&valid_canon).unwrap();
        let (del_mtime, del_size) = crate::indexer::file_stat(&deleted_canon).unwrap();
        let (dis_mtime, dis_size) = crate::indexer::file_stat(&disabled_canon).unwrap();
        let (out_mtime, out_size) = crate::indexer::file_stat(&outside_canon).unwrap();

        // 模拟 OCR 识别飞行期间发生的 4 类并发状态漂移：
        // 1) deleted.png 在磁盘上已被删除并从索引移除；
        std::fs::remove_file(&deleted_canon)?;
        updater.apply(&[PendingChange {
            path: deleted_canon.clone(),
            op: PendingOp::Remove,
        }])?;
        // 2) replaced.md 磁盘实际 (mtime, size) 与旧快照 (1, 1) 不匹配；
        // 3) root_b 被用户关闭了 OCR (`ocr_enabled = Some(false)`)；
        crate::meta::set_root_options(
            index_dir.path(),
            root_b.path(),
            crate::meta::RootOptions {
                respect_gitignore: None,
                ocr_enabled: Some(false),
                ..Default::default()
            },
        )?;
        // 4) outside.png 根本不落在任何已注册根内。

        let applied = updater.stage_and_commit_ocr_batch(&[
            (
                valid_canon.clone(),
                valid_mtime,
                valid_size,
                "ocr_valid_committed_token".to_string(),
            ),
            (
                deleted_canon,
                del_mtime,
                del_size,
                "ocr_deleted_ghost_resurrect_token".to_string(),
            ),
            (
                replaced_canon,
                1,
                1,
                "ocr_stale_overwrite_token".to_string(),
            ),
            (
                disabled_canon,
                dis_mtime,
                dis_size,
                "ocr_disabled_root_token".to_string(),
            ),
            (
                outside_canon,
                out_mtime,
                out_size,
                "ocr_outside_root_token".to_string(),
            ),
        ])?;

        assert_eq!(
            applied,
            vec![0],
            "只有磁盘 (mtime, size) 精确一致且仍在开启 OCR 的已注册根内的第 0 项允许落库"
        );
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("ocr_valid_committed_token", 10)?.len(), 1);
        assert!(
            searcher
                .search("ocr_deleted_ghost_resurrect_token", 10)?
                .is_empty(),
            "已删图片绝不能被迟到的 OCR 结果复活"
        );
        assert!(
            searcher.search("ocr_stale_overwrite_token", 10)?.is_empty(),
            "过期 (mtime, size) 的 OCR 结果不得覆盖新版文件"
        );
        assert_eq!(
            searcher.search("fresh_native_doc_token_v2", 10)?.len(),
            1,
            "新版文档内容必须保持完好"
        );
        assert!(searcher.search("ocr_disabled_root_token", 10)?.is_empty());
        assert!(searcher.search("ocr_outside_root_token", 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn apply_cancelable_aborts_large_upsert_tree_and_rolls_back_cleanly() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-cancel-").tempdir()?;
        std::fs::write(root.path().join("seed.md"), "seed_cancel_baseline")?;
        rebuild_index(index_dir.path(), root.path())?;

        let big_dir = root.path().join("big_tree");
        std::fs::create_dir_all(&big_dir)?;
        for i in 0..40 {
            std::fs::write(
                big_dir.join(format!("f_{i}.md")),
                format!("cancelled_tree_token_{i}"),
            )?;
        }

        let stop = AtomicBool::new(true);
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let res = updater.apply_cancelable(
            &[PendingChange {
                path: big_dir.canonicalize()?,
                op: PendingOp::UpsertTree,
            }],
            Some(&stop),
        )?;
        assert!(matches!(res, ApplyResult::Cancelled));

        // 取消回滚后：半途变更未提交，且写入端仍健康可用。
        let after = root.path().join("after_cancel.md");
        std::fs::write(&after, "healthy_after_cancel_token")?;
        let ok_outcome = updater.apply(&[PendingChange {
            path: after.canonicalize()?,
            op: PendingOp::Upsert,
        }])?;
        assert_eq!(ok_outcome.upserted, 1);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert!(searcher.search("cancelled_tree_token_0", 10)?.is_empty());
        assert_eq!(searcher.search("healthy_after_cancel_token", 10)?.len(), 1);
        Ok(())
    }
}
