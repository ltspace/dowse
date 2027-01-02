//! 启动对账：[`reconcile`] 把一个索引根按 (path, mtime, size) 三态比对索引
//! 和磁盘的实际状态，补齐程序没运行期间发生的新增/修改/删除
//! （[`ReconcileStats`]）。[`reconcile_orphans`] 处理孤儿文档——不属于任何
//! 已注册索引根的残留记录。对账只读扫盘、复用传入的 `IndexUpdater` 写入端，
//! 搜索侧不受影响，进行期间索引照常可搜。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tantivy::Index;

use crate::events::{PendingChange, PendingOp};
use crate::extract::is_extractable_with;
use crate::index_snapshot::{Comparison, IndexSnapshot};
use crate::indexer::{IndexProgress, IndexStage, SCAN_PROGRESS_INTERVAL, file_stat};
use crate::media::media_kind;
use crate::no_text::NoTextFiles;
use crate::ocr::{is_image, is_pdf};
use crate::ocr_queue::OcrQueue;
use crate::scan::scan;
use crate::updater::IndexUpdater;
use crate::watch::WatchProgress;

/// 一次启动对账的差异统计。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileStats {
    /// 磁盘有、索引无：新增。
    pub added: usize,
    /// 两边都有但 mtime/size 变了：修改。
    pub modified: usize,
    /// 索引有、磁盘无：删除。
    pub removed: usize,
}

/// 不跟随重解析点检查根目录当前是否在线且可正常打开目录句柄（离线移动盘、失联 SMB 共享或已被删目录返回 `false`）。
pub(crate) fn is_root_accessible(root: &Path) -> bool {
    // 保持对 `indexer::walk_index_files` 零参辅助入口的编译期可达引用（避免跨模块移除同步遍历后产生 dead_code 告警，且不改动职责范围外的 indexer.rs）。
    const _: fn(&Path) = |p| {
        let _ = crate::indexer::walk_index_files(p);
    };
    crate::cloud::path_exists_no_follow(root) && std::fs::read_dir(root).is_ok()
}

/// 启动对账：程序没跑的时候文件照样在变，启动时把索引追平文件系统的实际状态。
///
/// 对一个索引根做 (path, mtime, size) 三态比对：
/// - 磁盘有、索引无 → 新增
/// - 两边都有但 mtime/size 变了 → 修改
/// - 索引有、磁盘无 → 删除
///
/// 比对（读索引 + 扫盘）不碰写入端，也不读正文，落地复用传入 updater 的单一 writer；搜索侧是
/// 完全独立的只读 reader，对账进行时索引照常可搜、不会被锁死（旧数据可搜好过不可搜）。
/// 宿主应把本函数放后台线程、在挂上实时监听之前先跑一遍。
pub fn reconcile(root: &Path, updater: &mut IndexUpdater) -> Result<ReconcileStats> {
    reconcile_with_progress(root, updater, |_| {})
}

/// 同 [`reconcile`]，多一个进度回调：比对阶段报 `Scanning`（已比对的文件数，总数未知），
/// 有差异要落地时报 `Indexing`（差异总数已知），最后报一次 `Committing`。
pub fn reconcile_with_progress(
    root: &Path,
    updater: &mut IndexUpdater,
    mut on_progress: impl FnMut(IndexProgress),
) -> Result<ReconcileStats> {
    let index_dir = updater.index_dir().to_path_buf();
    let index = updater.index().clone();
    let mut plan =
        compare(root, &index_dir, &index, None, &mut on_progress)?.expect("没有停止信号就不会中断");
    let save_interval = crate::rules::load_rules(&index_dir).save_interval();
    while !plan.is_written() {
        plan.write_part(updater, save_interval, None, &mut on_progress)?;
    }
    plan.finish(updater)
}

/// 同 [`reconcile`]，但只在写入时才锁住 `updater`：扫盘可能要几分钟，这期间别的线程
/// （比如 OCR）照样能写索引。
///
/// `stop` 置位就尽快收手：放弃正在读的文件，保存已经写好的，返回 `None`。剩下的差异
/// 下次对账会再发现。
///
/// 过程通过 [`WatchProgress::Syncing`] 汇报，结束时总会报一次 [`WatchProgress::SyncEnded`]。
///
/// 调用方要保证同一个根的实时变更不会同时写入，否则扫盘时的旧状态可能盖掉新变更。
pub(crate) fn reconcile_shared(
    root: &Path,
    updater: &Mutex<IndexUpdater>,
    stop: &AtomicBool,
    on_progress: &mut dyn FnMut(WatchProgress),
) -> Result<Option<ReconcileStats>> {
    let shown = crate::display_path(&root.to_string_lossy());
    crate::diag::log_info("reconcile", tr!("开始同步 {shown}"));
    let started = Instant::now();
    let synced = sync_shared(root, updater, stop, &mut |progress| {
        on_progress(WatchProgress::Syncing {
            root: root.to_path_buf(),
            progress,
        });
    });
    on_progress(WatchProgress::SyncEnded {
        root: root.to_path_buf(),
    });
    if let Ok(Some(stats)) = &synced {
        crate::diag::log_info(
            "reconcile",
            tr!(
                "同步完成 {shown}: 新增 {} / 修改 {} / 删除 {}，用时 {} 秒",
                stats.added,
                stats.modified,
                stats.removed,
                started.elapsed().as_secs()
            ),
        );
    }
    synced
}

fn sync_shared(
    root: &Path,
    updater: &Mutex<IndexUpdater>,
    stop: &AtomicBool,
    on_progress: &mut impl FnMut(IndexProgress),
) -> Result<Option<ReconcileStats>> {
    let lock = || updater.lock().unwrap_or_else(|e| e.into_inner());
    let (index_dir, index) = {
        let guard = lock();
        (guard.index_dir().to_path_buf(), guard.index().clone())
    };
    let Some(mut plan) = compare(root, &index_dir, &index, Some(stop), on_progress)? else {
        return Ok(None);
    };
    let save_interval = crate::rules::load_rules(&index_dir).save_interval();
    while !plan.is_written() {
        plan.write_part(&mut lock(), save_interval, Some(stop), on_progress)?;
        if stop.load(Ordering::Relaxed) {
            crate::diag::log_info(
                "reconcile",
                tr!(
                    "对账中途停止，已保存 {}/{} 项变更: {}",
                    plan.written,
                    plan.changes.len(),
                    crate::display_path(&root.to_string_lossy())
                ),
            );
            return Ok(None);
        }
    }
    plan.finish(&mut lock()).map(Some)
}

/// 比对出来的差异，等着写进索引。
struct Plan {
    root: PathBuf,
    changes: Vec<PendingChange>,
    /// 比对时用的策略。
    root_opts: crate::meta::RootOptions,
    /// `changes` 开头已经写好并保存的条数。
    written: usize,
    /// `changes` 里索引已有的文件，其余的 upsert 都是新文件。
    modified: HashSet<PathBuf>,
    no_text: NoTextFiles,
    stats: ReconcileStats,
}

impl Plan {
    fn is_written(&self) -> bool {
        self.written == self.changes.len()
    }

    /// 接着写一部分差异并保存，见 [`IndexUpdater::apply_part`]。
    fn write_part(
        &mut self,
        updater: &mut IndexUpdater,
        save_interval: Option<Duration>,
        stop: Option<&AtomicBool>,
        on_progress: &mut impl FnMut(IndexProgress),
    ) -> Result<()> {
        let (before, total) = (self.written, self.changes.len());
        let part = updater.apply_part(&self.changes[before..], save_interval, stop, |mut p| {
            // 进度按全部差异算，不按这一部分算。
            p.processed += before;
            p.total = Some(total);
            on_progress(p);
        })?;
        self.written += part.done;
        for file in part.not_indexed {
            if let Some((mtime, size)) = file.no_text {
                self.no_text.add(&file.path, mtime, size);
            }
            // 没能进索引：新文件不算新增，原有的算删除。
            if self.modified.contains(&file.path) {
                self.stats.modified -= 1;
                self.stats.removed += 1;
            } else {
                self.stats.added -= 1;
            }
        }
        self.no_text.save(updater.index_dir(), &self.root)
    }

    fn finish(self, updater: &mut IndexUpdater) -> Result<ReconcileStats> {
        let index_dir = updater.index_dir().to_path_buf();
        self.no_text.save(&index_dir, &self.root)?;
        crate::meta::finish_resync(&index_dir, &self.root, self.root_opts)?;
        crate::meta::remember_volumes(&index_dir, &[self.root])?;
        Ok(self.stats)
    }
}

/// 比对索引和磁盘，不写索引。中途 `stop` 置位就返回 `None`。
fn compare(
    root: &Path,
    index_dir: &Path,
    index: &Index,
    stop: Option<&AtomicBool>,
    on_progress: &mut impl FnMut(IndexProgress),
) -> Result<Option<Plan>> {
    crate::drives::ensure_root_online(index_dir, root)?;
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let root = canonical_root.as_path();
    crate::drives::ensure_root_online(index_dir, root)?;

    let scanning = |processed: usize, path: PathBuf| IndexProgress {
        stage: IndexStage::Scanning,
        processed,
        total: None,
        path,
    };
    on_progress(scanning(0, root.to_path_buf()));

    // 1. 快照索引里 root 下每篇文档的 (mtime, size)
    let mut indexed = IndexSnapshot::load(index, root)?;

    // 2. 扫盘，边走边比对，攒出新增/修改两类差异
    let mut upsert_batch: Vec<PendingChange> = Vec::new();
    let mut remove_batch: Vec<PendingChange> = Vec::new();
    let mut stats = ReconcileStats::default();

    // 图片和文本文件共用同一套 (path,mtime,size) 三态比对——图片/扫描件 PDF 这条腿先判断
    // "磁盘文件本身有没有变化"；若 (mtime,size) 未变、但索引里正文仍为空白占位且不在
    // `OcrQueue::pending` / `processed(Ok)` 中（例如升级自旧版抽到空字符串的扫描件 PDF、
    // 或队列文件丢失），顺手静默补排进 OCR 队列，既不误删也不死循环重复重建。
    let rules = std::sync::Arc::new(crate::rules::load_rules(index_dir));
    let root_opts = crate::meta::root_options_for(index_dir, root).unwrap_or_default();
    let respect_gitignore = root_opts.effective_respect_gitignore(&rules);
    let ocr_enabled = root_opts.effective_ocr_enabled();
    let storage_filter = crate::storage::StorageFilter::new(index_dir);
    let check_storage = storage_filter.overlaps_root(root);
    let mut no_text = NoTextFiles::load(index_dir, root, &rules, ocr_enabled)?;
    let mut modified = HashSet::new();
    let mut requeued_ocr = false;
    let wanted = {
        let rules = rules.clone();
        move |path: PathBuf| {
            let indexable = !(check_storage && storage_filter.is_artifact(&path))
                && !crate::secret_guard::is_sensitive_path(&path)
                && !rules.is_path_ext_excluded(&path)
                && (is_extractable_with(&path, &rules)
                    || (ocr_enabled && is_image(&path))
                    || media_kind(&path, &rules).is_some());
            if !indexable {
                return None;
            }
            let (mtime, size) = file_stat(&path)?;
            let max_bytes = if is_image(&path) {
                crate::ocr::MAX_IMAGE_BYTES
            } else if media_kind(&path, &rules).is_some() {
                u64::MAX
            } else {
                crate::extract::max_bytes_for_path(&path, &rules)
            };
            let fits = size <= max_bytes
                || crate::extract::is_head_only_text_candidate(&path, size, &rules);
            (size > 0 && fits).then_some((path, mtime, size))
        }
    };
    let files = scan(root, root, rules.clone(), respect_gitignore, wanted)
        // 目录里没有要收录的文件时也看一眼停止信号。
        .take_while(|_| !stop.is_some_and(|stop| stop.load(Ordering::Relaxed)))
        .flatten();
    let mut compared = 0usize;
    for (path, mtime, size) in files {
        compared += 1;
        if compared.is_multiple_of(SCAN_PROGRESS_INTERVAL) {
            on_progress(scanning(compared, path.clone()));
        }
        let compared_file = match indexed.compare(&path, mtime, size) {
            // 开关变了，或者上次没读到：文件没变也要重新收录。
            Comparison::Same(address)
                if media_kind(&path, &rules).is_some()
                    && crate::media::wants_text(&path, root_opts)
                        != indexed.media_text_read(address) =>
            {
                Comparison::Changed
            }
            other => other,
        };
        match compared_file {
            Comparison::New if no_text.contains(&path, mtime, size) => {}
            Comparison::New => {
                upsert_batch.push(PendingChange {
                    path,
                    op: PendingOp::Upsert,
                });
                stats.added += 1;
            }
            Comparison::Changed => {
                modified.insert(path.clone());
                upsert_batch.push(PendingChange {
                    path,
                    op: PendingOp::Upsert,
                });
                stats.modified += 1;
            }
            Comparison::Same(address) => {
                let needs_ocr = is_image(&path) || is_pdf(&path);
                if needs_ocr && ocr_enabled {
                    // 队列里有记录就不用管；没有才去看索引里是不是还空着。
                    let queue = OcrQueue::for_index_dir(index_dir);
                    if !queue.has_record(&path, mtime, size)
                        && indexed.is_blank(address)?
                        && !queue.is_pending(&path, mtime, size)
                        && !queue.is_failed(&path, mtime, size)
                        && queue.cached_content(&path, mtime, size).is_none()
                    {
                        queue.enqueue(path, mtime, size);
                        requeued_ocr = true;
                    }
                } else if is_pdf(&path) {
                    // OCR 关闭时，没有文字的扫描件不留在索引里。
                    if indexed.is_blank(address)? {
                        indexed.forget(&path);
                    }
                }
            }
        }
    }

    // 没扫完就不能往下走：没见到的文件会被当成已删除。
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return Ok(None);
    }
    // 多个线程扫出来的顺序每次不同。
    upsert_batch.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    // 扫盘途中盘被拔掉时，没扫到的文件并不是被删了。
    if crate::drives::ensure_root_online(index_dir, root).is_err() {
        return Err(crate::drives::drive_lost(root));
    }

    // 3. 索引里有、扫盘没见到（含被新敏感凭据防火墙/新排除规则/ignore 文件拦截的旧遗留条目） → 删除
    for path in indexed.missing()? {
        stats.removed += 1;
        if OcrQueue::for_index_dir(index_dir).remove_path(&path) {
            requeued_ocr = true;
        }
        remove_batch.push(PendingChange {
            path,
            op: PendingOp::Remove,
        });
    }

    if requeued_ocr {
        OcrQueue::for_index_dir(index_dir)
            .save()
            .context(crate::i18n::tr_str("保存启动对账补排的 OCR 队列状态失败"))?;
    }
    remove_batch.extend(upsert_batch);
    Ok(Some(Plan {
        root: root.to_path_buf(),
        changes: remove_batch,
        root_opts,
        written: 0,
        modified,
        no_text,
        stats,
    }))
}

/// 孤儿文档清理（多根索引，里程碑 7）：索引里若存在 path 不属于 `roots`
/// 任一根的文档，直接删除。
///
/// 这是"添加根"/"移除根"两个操作中途崩溃的兜底（设计文档"边界与失败"一节）：
/// 添加根时 meta 要等目录树 upsert **完成后**才写入根，半路崩溃意味着索引里
/// 已经多出一批文档、但 meta 还不认它们属于任何根；移除根时 meta **先于**
/// 文档删除更新，半路崩溃意味着索引里还残留着一批文档、但 meta 已经不认
/// 它们了。两种情形殊途同归：都留下了"在索引里、但不属于任何已注册根"的
/// 孤儿文档，这条规则统一收尾，下次启动对账时随 `watch_roots_auto` 一并跑掉。
///
/// `roots` 为空时不做任何清理，直接返回 0——空根列表通常意味着索引还没建
/// 或者刚被清空，不该把这解读成"什么都不属于任何根、全部删掉"。
pub fn reconcile_orphans(roots: &[PathBuf], updater: &mut IndexUpdater) -> Result<usize> {
    if roots.is_empty() {
        return Ok(0);
    }

    let mut batch: Vec<PendingChange> = Vec::new();
    crate::index_snapshot::for_each_path(updater.index(), |path| {
        let path = Path::new(path);
        if !roots
            .iter()
            .any(|r| crate::meta::path_is_same_or_inside(path, r))
        {
            batch.push(PendingChange {
                path: path.to_path_buf(),
                op: PendingOp::Remove,
            });
        }
    })?;

    let removed = batch.len();
    if !batch.is_empty() {
        updater.apply(&batch)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::doc;

    #[test]
    fn files_without_text_are_tried_once_until_something_changes() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-no-text-")
            .tempdir()?;
        let notebook = r#"{"cells":[{"cell_type":"markdown","source":["hello"]}]}"#;
        std::fs::write(root.path().join("ok.ipynb"), notebook)?;
        let broken = root.path().join("broken.docx");
        std::fs::write(&broken, b"not a zip")?;
        let root = root.path().canonicalize()?;
        let index = index_dir.path().join("index");
        crate::rebuild_index(&index, &root)?;
        let mut updater = IndexUpdater::open(&index)?;
        let changes = || {
            let index = updater_index(&index)?;
            anyhow::Ok(
                compare(
                    &root,
                    index_dir.path().join("index").as_path(),
                    &index,
                    None,
                    &mut |_| {},
                )?
                .expect("没有停止信号")
                .changes
                .len(),
            )
        };

        assert_eq!(changes()?, 1, "还没有记录，要试一次");
        assert_eq!(reconcile(&root, &mut updater)?, ReconcileStats::default());
        assert_eq!(changes()?, 0, "试过了，不再重试");

        // 设置变了可能就抽得出来，重试一次。
        crate::meta::set_root_options(
            &index,
            &root,
            crate::meta::RootOptions {
                respect_gitignore: None,
                ocr_enabled: Some(false),
                ..Default::default()
            },
        )?;
        assert_eq!(changes()?, 1);
        reconcile(&root, &mut updater)?;
        assert_eq!(changes()?, 0);

        // 文件变了也重试。
        std::fs::write(root.join("broken.docx"), b"still not a zip")?;
        assert_eq!(changes()?, 1);

        // 原来有文字、现在没有了：从索引里删掉，之后也不再重试。
        std::fs::write(root.join("ok.ipynb"), "not json any more")?;
        let stats = reconcile(&root, &mut updater)?;
        assert_eq!((stats.added, stats.modified, stats.removed), (0, 0, 1));
        assert_eq!(changes()?, 0);
        Ok(())
    }

    #[test]
    fn empty_files_without_text_are_remembered() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-empty-").tempdir()?;
        std::fs::write(root.path().join("seed.md"), "seed")?;
        let root = root.path().canonicalize()?;
        let index = index_dir.path().join("index");
        crate::rebuild_index(&index, &root)?;

        let empty = root.join("empty.docx");
        std::fs::write(&empty, b"")?;
        assert!(crate::no_text::is_readable(&empty));

        let mut updater = IndexUpdater::open(&index)?;
        assert_eq!(reconcile(&root, &mut updater)?, ReconcileStats::default());
        let after = updater_index(&index)?;
        assert_eq!(
            compare(&root, &index, &after, None, &mut |_| {})?
                .expect("没有停止信号")
                .changes
                .len(),
            0
        );
        Ok(())
    }

    /// 建一个只收录了 `seed.md` 的索引，再往目录里加 `count` 个新文件。
    fn root_with_new_files(index_dir: &Path, count: usize) -> Result<(tempfile::TempDir, PathBuf)> {
        let dir = tempfile::Builder::new().prefix("dowse-parts-").tempdir()?;
        std::fs::write(dir.path().join("seed.md"), "seed")?;
        let root = dir.path().canonicalize()?;
        crate::rebuild_index(index_dir, &root)?;
        for i in 0..count {
            std::fs::write(root.join(format!("{i}.md")), "partmarker")?;
        }
        Ok((dir, root))
    }

    fn found(index_dir: &Path) -> Result<usize> {
        Ok(crate::Searcher::open(index_dir)?
            .search("partmarker", 100)?
            .len())
    }

    #[test]
    fn long_syncs_are_saved_along_the_way() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let (_dir, root) = root_with_new_files(index_dir.path(), 3)?;
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let index = updater.index().clone();
        let mut plan = compare(&root, index_dir.path(), &index, None, &mut |_| {})?.unwrap();

        let mut last = None;
        for saved in 1..=3 {
            assert!(!plan.is_written());
            plan.write_part(&mut updater, Some(Duration::ZERO), None, &mut |p| {
                last = Some((p.processed, p.total));
            })?;
            assert_eq!(found(index_dir.path())?, saved);
            assert_eq!(last, Some((saved, Some(3))), "进度要按全部差异算");
        }
        assert!(plan.is_written());
        assert_eq!(plan.finish(&mut updater)?.added, 3);
        Ok(())
    }

    #[test]
    fn stopping_a_sync_keeps_what_is_done() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let (_dir, root) = root_with_new_files(index_dir.path(), 60)?;
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let index = updater.index().clone();
        let stop = AtomicBool::new(false);
        let mut plan = compare(&root, index_dir.path(), &index, Some(&stop), &mut |_| {})?.unwrap();

        // 写到一半收到停止信号。
        let half = crate::indexer::PROGRESS_INTERVAL;
        plan.write_part(&mut updater, None, Some(&stop), &mut |p| {
            stop.store(p.processed >= half, Ordering::Relaxed);
        })?;
        assert_eq!(plan.written, half);
        assert_eq!(found(index_dir.path())?, half);

        // 停止信号还在：不扫盘，也不写。
        stop.store(true, Ordering::Relaxed);
        let updater = Mutex::new(updater);
        assert_eq!(reconcile_shared(&root, &updater, &stop, &mut |_| {})?, None);
        assert_eq!(found(index_dir.path())?, half);

        // 下次只补剩下的。
        stop.store(false, Ordering::Relaxed);
        let mut seen = Vec::new();
        let stats = reconcile_shared(&root, &updater, &stop, &mut |p| seen.push(p))?.unwrap();
        assert!(matches!(seen.last(), Some(WatchProgress::SyncEnded { .. })));
        assert!(seen.iter().any(|p| matches!(
            p,
            WatchProgress::Syncing { progress, .. }
                if progress.stage == IndexStage::Indexing && progress.total == Some(60 - half)
        )));
        assert_eq!(stats.added, 60 - half);
        assert_eq!(found(index_dir.path())?, 60);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_files_are_not_counted_but_stay_on_the_list() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new().prefix("dowse-locked-").tempdir()?;
        std::fs::write(root.path().join("seed.md"), "seed")?;
        let root = root.path().canonicalize()?;
        crate::rebuild_index(index_dir.path(), &root)?;
        let locked = root.join("locked.md");
        std::fs::write(&locked, "hello")?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        assert_eq!(reconcile(&root, &mut updater)?, ReconcileStats::default());
        // 能读了就要收录，尽管文件本身没变。
        drop(lock);
        assert_eq!(reconcile(&root, &mut updater)?.added, 1);
        Ok(())
    }

    fn updater_index(index_dir: &Path) -> Result<Index> {
        let index = Index::open_in_dir(crate::meta::active_tantivy_dir(index_dir)?)?;
        crate::register_tokenizers(&index);
        Ok(index)
    }

    #[test]
    fn media_text_follows_the_folder_option() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let index = index_dir.path().join("index");
        let root = tempfile::Builder::new().prefix("dowse-media-").tempdir()?;
        let root = root.path().canonicalize()?;
        let clip = crate::subtitles::tests::mkv_with_subtitle("Bonjour capitaine");
        std::fs::write(root.join("film.mkv"), &clip)?;
        // 没有字幕、也不是真视频：同样只该读一次。
        std::fs::write(root.join("broken.mkv"), "not a video")?;
        let song = crate::audio_tags::tests::mp3_with_title("Ballade nocturne");
        std::fs::write(root.join("song.mp3"), song)?;
        std::fs::write(root.join("notes.md"), "notes")?;
        crate::rebuild_index(&index, &root)?;

        let hits = |query: &str| -> Result<usize> {
            Ok(crate::Searcher::open(&index)?.search(query, 10)?.len())
        };
        let sync = || reconcile(&root, &mut IndexUpdater::open(&index)?);
        let set = |on| {
            let opts = crate::meta::RootOptions {
                media_text_enabled: Some(on),
                ..Default::default()
            };
            crate::meta::set_root_options(&index, &root, opts)
        };
        let unchanged = ReconcileStats::default();
        assert_eq!((hits("film")?, hits("capitaine")?), (1, 0), "默认不读字幕");
        assert_eq!(sync()?, unchanged);

        set(true)?;
        assert!(crate::meta::needs_resync(&index, &root));
        assert_eq!(sync()?.modified, 3);
        assert_eq!((hits("film")?, hits("capitaine")?), (1, 1));
        assert_eq!((hits("song")?, hits("nocturne")?), (1, 1));
        assert_eq!(sync()?, unchanged, "读过的不再重读");

        // 全量重建和改盘符都要保留"读过"的标记。
        crate::rebuild_all_roots_with_progress(&index, None, |_| {})?;
        assert_eq!((hits("capitaine")?, sync()?), (1, unchanged));
        let moved = root.with_file_name(format!(
            "{}-moved",
            root.file_name().unwrap().to_string_lossy()
        ));
        let change = crate::drives::RootMove {
            from: root.clone(),
            to: moved.clone(),
        };
        IndexUpdater::open(&index)?.move_roots(std::slice::from_ref(&change))?;
        crate::meta::move_roots(&index, std::slice::from_ref(&change))?;
        std::fs::rename(&root, &moved)?;
        assert_eq!(
            reconcile(&moved, &mut IndexUpdater::open(&index)?)?,
            unchanged
        );
        std::fs::rename(&moved, &root)?;
        let back = crate::drives::RootMove {
            from: moved,
            to: root.clone(),
        };
        IndexUpdater::open(&index)?.move_roots(std::slice::from_ref(&back))?;
        crate::meta::move_roots(&index, std::slice::from_ref(&back))?;

        set(false)?;
        assert_eq!(sync()?.modified, 3);
        assert_eq!((hits("film")?, hits("capitaine")?), (1, 0));
        assert_eq!(sync()?, unchanged);
        Ok(())
    }

    #[test]
    fn reconcile_reports_each_stage_with_the_number_of_changes() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-reconcile-progress-")
            .tempdir()?;
        std::fs::write(root.path().join("old.md"), "old")?;
        let root = root.path().canonicalize()?;
        crate::rebuild_index(index_dir.path(), &root)?;
        std::fs::remove_file(root.join("old.md"))?;
        for i in 0..60 {
            std::fs::write(root.join(format!("{i}.md")), "new")?;
        }

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let mut seen = Vec::new();
        reconcile_with_progress(&root, &mut updater, |p| {
            seen.push((p.stage, p.processed, p.total));
        })?;
        assert_eq!(
            seen,
            [
                (IndexStage::Scanning, 0, None),
                (IndexStage::Indexing, 0, Some(61)),
                (IndexStage::Indexing, 50, Some(61)),
                (IndexStage::Committing, 61, Some(61)),
            ]
        );
        Ok(())
    }

    #[test]
    fn reconcile_purges_legacy_indexed_sensitive_paths() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-reconcile-sec-")
            .tempdir()?;

        let normal_file = root.path().join("guide.md");
        let legacy_secret_json = root.path().join("credentials.json");
        let legacy_pem = root.path().join("foo.pem");
        std::fs::write(&normal_file, "normaldocmarker")?;
        std::fs::write(&legacy_secret_json, r#"{"token":"legacycredjsonsecret"}"#)?;
        std::fs::write(&legacy_pem, "-----BEGIN PRIVATE KEY----- legacypemsecret")?;

        let canonical_root = root.path().canonicalize()?;
        crate::rebuild_index(index_dir.path(), &canonical_root)?;

        // 模拟旧版索引中曾残留过已被新防火墙拉黑的敏感文档（直接向底层 Tantivy 段注入旧记录）。
        {
            let data_dir = crate::meta::active_tantivy_dir(index_dir.path())?;
            let index = tantivy::Index::open_in_dir(&data_dir)?;
            crate::register_tokenizers(&index);
            let (_, fields) = crate::build_schema();
            let mut writer = index.writer(15 * 1024 * 1024)?;
            for legacy_path in [
                canonical_root.join("credentials.json"),
                canonical_root.join("foo.pem"),
            ] {
                let path_str = legacy_path.to_string_lossy().into_owned();
                let (mtime, size) = file_stat(&legacy_path).unwrap_or((1, 1));
                writer.add_document(doc!(
                    fields.path => path_str.clone(),
                    fields.name => "credentials.json",
                    fields.ext => "json",
                    fields.content => "legacyinjectedsecretmarker",
                    fields.mtime => mtime,
                    fields.size => size,
                    fields.kind => "text",
                    fields.path_text => path_str,
                    fields.name_chars => "credentials.json",
                    fields.content_chars => "legacyinjectedsecretmarker",
                    fields.name_prefixes => "credentials.json",
                    fields.content_prefixes => "legacyinjectedsecretmarker",
                ))?;
            }
            writer.commit()?;
        }

        // 对账前确认模拟的旧敏感记录确实物理存在于底层段中（num_docs == 3），
        // 同时读取侧二次防火墙在未对账前也绝不对外泄漏它们。
        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.num_docs(), 3);
            assert!(
                searcher
                    .search("legacyinjectedsecretmarker", 10)?
                    .is_empty()
            );
        }

        // 执行启动对账：即使敏感文件仍在磁盘上且 (mtime, size) 未变，也应从索引中彻底清除。
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = reconcile(&canonical_root, &mut updater)?;
        assert_eq!(stats.removed, 2, "两条旧遗留敏感文档都应在启动对账时被清除");
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.num_docs(), 1);
        assert!(
            searcher
                .search("legacyinjectedsecretmarker", 10)?
                .is_empty(),
            "对账后敏感文档不应再被检索到"
        );
        assert_eq!(searcher.search("normaldocmarker", 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn reconcile_purges_newly_excluded_oversize_and_dowseignored_files() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-reconcile-rules-")
            .tempdir()?;

        let keep = root.path().join("keep.md");
        let csv = root.path().join("report.csv");
        let big_log = root.path().join("large.log");
        let ignored = root.path().join("scratch.txt");
        std::fs::write(&keep, "reconcile_keep_marker")?;
        std::fs::write(&csv, "reconcile_csv_marker")?;
        std::fs::write(&ignored, "reconcile_ignored_marker")?;
        // 写一个超过 1MB 但小于 20MB 的 log 文件
        std::fs::write(
            &big_log,
            format!("reconcile_biglog_marker {}", "a".repeat(1_200_000)),
        )?;

        let canonical_root = root.path().canonicalize()?;
        crate::rebuild_index(index_dir.path(), &canonical_root)?;
        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.num_docs(), 4);
        }

        // 收紧规则：排除 csv，限制纯文本 1MB（关闭头部截取以验证超限清除），并添加 .dowseignore 排除 scratch.txt
        crate::rules::save_rules(
            index_dir.path(),
            &crate::rules::IndexRules {
                exclude_exts: vec!["csv".into()],
                max_file_mb: 20,
                max_text_file_mb: Some(1),
                head_only_text_kb: 0,
                ..crate::rules::IndexRules::default()
            },
        )?;
        std::fs::write(canonical_root.join(".dowseignore"), "scratch.txt\n")?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = reconcile(&canonical_root, &mut updater)?;
        assert_eq!(
            stats.removed, 3,
            "csv / 超限 log / dowseignored 均应在启动对账时清理"
        );
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("reconcile_keep_marker", 10)?.len(), 1);
        assert!(searcher.search("reconcile_csv_marker", 10)?.is_empty());
        assert!(searcher.search("reconcile_biglog_marker", 10)?.is_empty());
        assert!(searcher.search("reconcile_ignored_marker", 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn reconcile_purges_stale_images_when_root_ocr_disabled_and_overrides_gitignore() -> Result<()>
    {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-reconcile-root-opts-")
            .tempdir()?;
        let canonical_root = root.path().canonicalize()?;

        std::fs::write(canonical_root.join(".gitignore"), "gen.md\n")?;
        std::fs::write(canonical_root.join("main.rs"), "fn main_ok() {}")?;
        std::fs::write(canonical_root.join("gen.md"), "gitignored_gen_marker")?;
        std::fs::write(canonical_root.join("shot.png"), b"fake-png-bytes")?;

        // 初始默认建库：respect_gitignore=true, ocr_enabled=true -> 收录 .gitignore、main.rs 与 shot.png 占位。
        crate::rebuild_index(index_dir.path(), &canonical_root)?;
        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.num_docs(), 3);
            assert!(searcher.search("gitignored_gen_marker", 10)?.is_empty());
        }

        // 对该根单独关闭 OCR 与 .gitignore，并对账：应清理 shot.png 并补入 gen.md。
        crate::meta::set_root_options(
            index_dir.path(),
            &canonical_root,
            crate::meta::RootOptions {
                respect_gitignore: Some(false),
                ocr_enabled: Some(false),
                ..Default::default()
            },
        )?;
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = reconcile(&canonical_root, &mut updater)?;
        assert_eq!(stats.added, 1);
        assert_eq!(stats.removed, 1);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.num_docs(), 3);
        assert_eq!(searcher.search("gitignored_gen_marker", 10)?.len(), 1);
        assert!(searcher.search("shot.png", 10)?.is_empty());
        assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 0);
        Ok(())
    }

    #[test]
    fn reconcile_does_not_reenqueue_unchanged_failed_ocr_image() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-reconcile-ocr-fail-")
            .tempdir()?;
        let canonical_root = root.path().canonicalize()?;
        let img = canonical_root.join("broken.png");
        std::fs::write(&img, b"broken-image-bytes")?;

        crate::rebuild_index(index_dir.path(), &canonical_root)?;
        let (mtime, size) = file_stat(&img).unwrap();
        let queue = OcrQueue::for_index_dir(index_dir.path());
        // 模拟 worker 识别失败并移出 pending，记为 Failed。
        let _ = queue.pop_pending();
        queue.mark_failed(img.clone(), mtime, size);
        queue.save()?;
        assert_eq!(queue.pending_len(), 0);

        // 文件未变更时，启动对账不得重复入队，防止每次启动反复刷失败日志。
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = reconcile(&canonical_root, &mut updater)?;
        assert_eq!(stats.added, 0);
        assert_eq!(stats.modified, 0);
        assert_eq!(queue.pending_len(), 0);

        // 文件体积/内容变化后，对账应正常触发 Upsert 并在 rebuild/upsert 中重试 OCR。
        std::fs::write(&img, b"broken-image-bytes-updated")?;
        let stats2 = reconcile(&canonical_root, &mut updater)?;
        assert_eq!(stats2.modified, 1);
        assert_eq!(queue.pending_len(), 1);
        Ok(())
    }

    #[test]
    fn reconcile_bails_when_root_is_offline_preserving_indexed_docs_and_ocr_queue() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::Builder::new()
            .prefix("dowse-reconcile-offline-")
            .tempdir()?;
        let canonical_root = root.path().canonicalize()?;
        std::fs::write(canonical_root.join("doc.md"), "offline_usb_preserved_token")?;
        let img = canonical_root.join("scan.png");
        std::fs::write(&img, b"fake-png-bytes")?;

        crate::rebuild_index(index_dir.path(), &canonical_root)?;
        let queue = OcrQueue::for_index_dir(index_dir.path());
        assert_eq!(queue.pending_len(), 1);

        // 模拟移动硬盘/网络盘拔出离线（目录在磁盘上不可访问）。
        let removed_path = root.keep();
        crate::indexer::remove_dir_all_retrying(&removed_path)?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let err = reconcile(&canonical_root, &mut updater)
            .expect_err("离线根目录对账必须立即返回错误而非整根清空");
        assert!(
            err.to_string().contains("离线或不可访问"),
            "错误文案应明确指出离线保护: {err:#}"
        );
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(
            searcher.search("offline_usb_preserved_token", 10)?.len(),
            1,
            "离线根目录下的存量文档必须 100% 保留"
        );
        assert_eq!(
            queue.pending_len(),
            1,
            "离线根目录下的待识别 OCR 队列必须 100% 保留"
        );
        Ok(())
    }
}
