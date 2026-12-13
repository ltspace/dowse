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
use crate::extract::is_extractable;
use crate::indexer::{file_stat, walk_index_files};
use crate::ocr::{is_image, is_pdf};
use crate::ocr_queue::OcrQueue;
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
    // 1. 快照索引里 root 下每篇文档的 (mtime, size)
    let indexed = snapshot_indexed(updater, root)?;

    // 2. 扫盘，边走边比对，攒出新增/修改两类差异
    let mut batch: Vec<PendingChange> = Vec::new();
    let mut stats = ReconcileStats::default();
    let mut seen: HashSet<PathBuf> = HashSet::with_capacity(indexed.len());

    // 图片和文本文件共用同一套 (path,mtime,size) 三态比对——图片/扫描件 PDF 这条腿先判断
    // "磁盘文件本身有没有变化"；若 (mtime,size) 未变、但索引里正文仍为空白占位且不在
    // `OcrQueue::pending` / `processed(Ok)` 中（例如升级自旧版抽到空字符串的扫描件 PDF、
    // 或队列文件丢失），顺手静默补排进 OCR 队列，既不误删也不死循环重复重建。
    let index_dir = updater.index_dir().to_path_buf();
    let mut requeued_ocr = false;
    for path in walk_index_files(root)
        .filter(|p| !crate::storage::is_storage_artifact(p, &index_dir))
        .filter(|p| !crate::secret_guard::is_sensitive_path(p))
        .filter(|p| is_extractable(p) || is_image(p))
    {
        let Some((mtime, size)) = file_stat(&path) else {
            continue;
        };
        seen.insert(path.clone());
        match indexed.get(&path) {
            None => {
                batch.push(PendingChange {
                    path,
                    op: PendingOp::Upsert,
                });
                stats.added += 1;
            }
            Some(&snap) => {
                if snap.mtime != mtime || snap.size != size {
                    batch.push(PendingChange {
                        path,
                        op: PendingOp::Upsert,
                    });
                    stats.modified += 1;
                } else if snap.content_blank && (is_image(&path) || is_pdf(&path)) {
                    let queue = OcrQueue::for_index_dir(&index_dir);
                    if !queue.is_pending(&path, mtime, size)
                        && queue.cached_content(&path, mtime, size).is_none()
                    {
                        queue.enqueue(path, mtime, size);
                        requeued_ocr = true;
                    }
                }
            }
        }
    }

    // 3. 索引里有、扫盘没见到（含被新敏感凭据防火墙拦截的旧遗留条目） → 删除
    for path in indexed.keys() {
        if !seen.contains(path) {
            batch.push(PendingChange {
                path: path.clone(),
                op: PendingOp::Remove,
            });
            stats.removed += 1;
            if crate::secret_guard::is_sensitive_path(path)
                && OcrQueue::for_index_dir(&index_dir).cancel_pending(path)
            {
                requeued_ocr = true;
            }
        }
    }

    if requeued_ocr {
        OcrQueue::for_index_dir(&index_dir)
            .save()
            .context("保存启动对账补排的 OCR 队列状态失败")?;
    }
    if !batch.is_empty() {
        updater.apply(&batch)?;
    }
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
        if !roots.iter().any(|r| pbuf.starts_with(r)) {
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

#[derive(Clone, Copy)]
struct IndexedDocSnap {
    mtime: i64,
    size: u64,
    content_blank: bool,
}

/// 读出索引里 root 前缀下所有文档的 (path -> (mtime, size, content_blank))。
/// 用手动重载的只读 reader（不起后台线程），AllQuery 收集全部存活文档。
fn snapshot_indexed(
    updater: &IndexUpdater,
    root: &Path,
) -> Result<HashMap<PathBuf, IndexedDocSnap>> {
    let reader = updater
        .index()
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;
    let searcher = reader.searcher();
    let fields = updater.fields();

    let hits = searcher.search(&AllQuery, &DocSetCollector)?;
    let mut map = HashMap::with_capacity(hits.len());
    for addr in hits {
        let doc: TantivyDocument = searcher.doc(addr)?;
        let Some(path) = doc.get_first(fields.path).and_then(|v| v.as_str()) else {
            continue;
        };
        let pbuf = PathBuf::from(path);
        // 只对账这个根下的文档，多个根各扫各的，互不干扰。
        if !pbuf.starts_with(root) {
            continue;
        }
        let mtime = doc
            .get_first(fields.mtime)
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let size = doc
            .get_first(fields.size)
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let content_blank = doc
            .get_first(fields.content)
            .and_then(|v| v.as_str())
            .is_none_or(|s| s.trim().is_empty());
        map.insert(
            pbuf,
            IndexedDocSnap {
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

        // 对账前确认模拟的旧敏感记录确实存在于索引中。
        {
            let searcher = crate::Searcher::open(index_dir.path())?;
            assert_eq!(searcher.search("legacyinjectedsecretmarker", 10)?.len(), 2);
        }

        // 执行启动对账：即使敏感文件仍在磁盘上且 (mtime, size) 未变，也应从索引中彻底清除。
        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = reconcile(&canonical_root, &mut updater)?;
        assert_eq!(stats.removed, 2, "两条旧遗留敏感文档都应在启动对账时被清除");
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert!(
            searcher
                .search("legacyinjectedsecretmarker", 10)?
                .is_empty(),
            "对账后敏感文档不应再被检索到"
        );
        assert_eq!(searcher.search("normaldocmarker", 10)?.len(), 1);
        Ok(())
    }
}
