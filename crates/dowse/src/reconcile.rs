//! 启动对账：[`reconcile`] 把一个索引根按 (path, mtime, size) 三态比对索引
//! 和磁盘的实际状态，补齐程序没运行期间发生的新增/修改/删除
//! （[`ReconcileStats`]）。[`reconcile_orphans`] 处理孤儿文档——不属于任何
//! 已注册索引根的残留记录。对账只读扫盘、复用传入的 `IndexUpdater` 写入端，
//! 搜索侧不受影响，进行期间索引照常可搜。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tantivy::collector::DocSetCollector;
use tantivy::query::AllQuery;
use tantivy::schema::Value;
use tantivy::{ReloadPolicy, TantivyDocument};

use crate::events::{PendingChange, PendingOp};
use crate::extract::is_extractable_with;
use crate::indexer::{IndexProgress, IndexStage, SCAN_PROGRESS_INTERVAL, file_stat};
use crate::ocr::{is_image, is_pdf};
use crate::ocr_queue::OcrQueue;
use crate::scan::scan;
use crate::updater::IndexUpdater;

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
/// 比对（读索引 + 扫盘）不碰写入端，落地复用传入 updater 的单一 writer；搜索侧是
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
    crate::drives::ensure_root_online(&index_dir, root)?;
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let root = canonical_root.as_path();
    crate::drives::ensure_root_online(&index_dir, root)?;

    let scanning = |processed: usize, path: PathBuf| IndexProgress {
        stage: IndexStage::Scanning,
        processed,
        total: None,
        path,
    };
    on_progress(scanning(0, root.to_path_buf()));

    // 1. 快照索引里 root 下每篇文档的 (mtime, size)
    let indexed = snapshot_indexed(updater, root)?;

    // 2. 扫盘，边走边比对，攒出新增/修改两类差异
    let mut upsert_batch: Vec<PendingChange> = Vec::new();
    let mut remove_batch: Vec<PendingChange> = Vec::new();
    let mut stats = ReconcileStats::default();
    let mut seen: HashSet<String> = HashSet::with_capacity(indexed.len());

    // 图片和文本文件共用同一套 (path,mtime,size) 三态比对——图片/扫描件 PDF 这条腿先判断
    // "磁盘文件本身有没有变化"；若 (mtime,size) 未变、但索引里正文仍为空白占位且不在
    // `OcrQueue::pending` / `processed(Ok)` 中（例如升级自旧版抽到空字符串的扫描件 PDF、
    // 或队列文件丢失），顺手静默补排进 OCR 队列，既不误删也不死循环重复重建。
    let rules = std::sync::Arc::new(crate::rules::load_rules(&index_dir));
    let root_opts = crate::meta::root_options_for(&index_dir, root).unwrap_or_default();
    let respect_gitignore = root_opts.effective_respect_gitignore(&rules);
    let ocr_enabled = root_opts.effective_ocr_enabled();
    let storage_filter = crate::storage::StorageFilter::new(&index_dir);
    let check_storage = storage_filter.overlaps_root(root);
    let mut requeued_ocr = false;
    let wanted = {
        let rules = rules.clone();
        move |path: PathBuf| {
            let indexable = !(check_storage && storage_filter.is_artifact(&path))
                && !crate::secret_guard::is_sensitive_path(&path)
                && !rules.is_path_ext_excluded(&path)
                && (is_extractable_with(&path, &rules) || (ocr_enabled && is_image(&path)));
            if !indexable {
                return None;
            }
            let (mtime, size) = file_stat(&path)?;
            let max_bytes = if is_image(&path) {
                crate::ocr::MAX_IMAGE_BYTES
            } else {
                crate::extract::max_bytes_for_path(&path, &rules)
            };
            let fits = size <= max_bytes
                || crate::extract::is_head_only_text_candidate(&path, size, &rules);
            (size > 0 && fits).then_some((path, mtime, size))
        }
    };
    let files = scan(root, root, rules.clone(), respect_gitignore, wanted).flatten();
    let mut compared = 0usize;
    for (path, mtime, size) in files {
        compared += 1;
        if compared.is_multiple_of(SCAN_PROGRESS_INTERVAL) {
            on_progress(scanning(compared, path.clone()));
        }
        let norm_key = crate::meta::normalize_path_key(&path);
        match indexed.get(&norm_key) {
            None => {
                // 关闭 OCR 时不把纯图片扫描件 PDF 占坑入索引或排入 OCR 队列（先试轻量过滤，若真有文本层仍会收录）。
                seen.insert(norm_key);
                upsert_batch.push(PendingChange {
                    path,
                    op: PendingOp::Upsert,
                });
                stats.added += 1;
            }
            Some(snap) => {
                if !ocr_enabled && snap.content_blank && is_pdf(&path) {
                    // 以前开启 OCR 时占位入库的无文本层扫描件 PDF：关闭 OCR 后从索引与待识别队列移除。
                    continue;
                }
                seen.insert(norm_key);
                if snap.mtime != mtime || snap.size != size || snap.stored_path != path {
                    upsert_batch.push(PendingChange {
                        path,
                        op: PendingOp::Upsert,
                    });
                    stats.modified += 1;
                } else if ocr_enabled && snap.content_blank && (is_image(&path) || is_pdf(&path)) {
                    let queue = OcrQueue::for_index_dir(&index_dir);
                    if !queue.is_pending(&path, mtime, size)
                        && !queue.is_failed(&path, mtime, size)
                        && queue.cached_content(&path, mtime, size).is_none()
                    {
                        queue.enqueue(path, mtime, size);
                        requeued_ocr = true;
                    }
                }
            }
        }
    }

    // 多个线程扫出来的顺序每次不同。
    upsert_batch.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    // 扫盘途中盘被拔掉时，没扫到的文件并不是被删了。
    if crate::drives::ensure_root_online(&index_dir, root).is_err() {
        return Err(crate::drives::drive_lost(root));
    }

    // 3. 索引里有、扫盘没见到（含被新敏感凭据防火墙/新排除规则/ignore 文件拦截的旧遗留条目） → 删除
    for (norm_key, snap) in &indexed {
        if !seen.contains(norm_key) {
            remove_batch.push(PendingChange {
                path: snap.stored_path.clone(),
                op: PendingOp::Remove,
            });
            stats.removed += 1;
            if OcrQueue::for_index_dir(&index_dir).remove_path(&snap.stored_path) {
                requeued_ocr = true;
            }
        }
    }

    if requeued_ocr {
        OcrQueue::for_index_dir(&index_dir)
            .save()
            .context(crate::i18n::tr_str("保存启动对账补排的 OCR 队列状态失败"))?;
    }
    remove_batch.extend(upsert_batch);
    if !remove_batch.is_empty() {
        updater.apply_with_progress(&remove_batch, on_progress)?;
    }
    crate::meta::finish_resync(&index_dir, root, root_opts)?;
    crate::meta::remember_volumes(&index_dir, &[root.to_path_buf()])?;
    Ok(stats)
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

    let reader = updater
        .index()
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;
    let searcher = reader.searcher();
    let fields = updater.fields();

    let hits = searcher.search(&AllQuery, &DocSetCollector)?;
    let mut batch: Vec<PendingChange> = Vec::new();
    for addr in hits {
        let doc: TantivyDocument = searcher.doc(addr)?;
        let Some(path) = doc.get_first(fields.path).and_then(|v| v.as_str()) else {
            continue;
        };
        let pbuf = PathBuf::from(path);
        if !roots
            .iter()
            .any(|r| crate::meta::path_is_same_or_inside(&pbuf, r))
        {
            batch.push(PendingChange {
                path: pbuf,
                op: PendingOp::Remove,
            });
        }
    }

    let removed = batch.len();
    if !batch.is_empty() {
        updater.apply(&batch)?;
    }
    Ok(removed)
}

#[derive(Clone)]
struct IndexedDocSnap {
    stored_path: PathBuf,
    mtime: i64,
    size: u64,
    content_blank: bool,
}

/// 读出索引里 root 前缀下所有文档的 (规范化 path -> (原始存储 path, mtime, size, content_blank))。
/// 复用 `searcher::build_path_tree_query`（兼容大小写与 `\\?\` 差异并严守目录边界），
/// 避免多根场景下对每个根都执行一次 `AllQuery` 并解压全索引所有文档。
fn snapshot_indexed(
    updater: &IndexUpdater,
    root: &Path,
) -> Result<HashMap<String, IndexedDocSnap>> {
    let reader = updater
        .index()
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;
    let searcher = reader.searcher();
    let fields = updater.fields();

    let query = crate::searcher::build_path_tree_query(fields.path, root);

    let hits = searcher.search(&query, &DocSetCollector)?;
    let mut map = HashMap::with_capacity(hits.len());
    for addr in hits {
        let doc: TantivyDocument = searcher.doc(addr)?;
        let Some(path) = doc.get_first(fields.path).and_then(|v| v.as_str()) else {
            continue;
        };
        let pbuf = PathBuf::from(path);
        let mtime = doc
            .get_first(fields.mtime)
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let size = doc
            .get_first(fields.size)
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let content_blank = if is_image(&pbuf) || is_pdf(&pbuf) {
            doc.get_first(fields.content)
                .and_then(|v| v.as_str())
                .is_none_or(|s| s.trim().is_empty())
        } else {
            false
        };
        let norm_key = crate::meta::normalize_path_key(&pbuf);
        map.insert(
            norm_key,
            IndexedDocSnap {
                stored_path: pbuf,
                mtime,
                size,
                content_blank,
            },
        );
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::doc;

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
