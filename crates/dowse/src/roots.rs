//! 多根索引（里程碑 7）的三个核心操作：添加根 / 移除根 / 重建单根。
//!
//! 语义表见设计文档"核心操作语义"一节。三个函数都要求调用方传入一个已经
//! 打开的 `&mut IndexUpdater`，而不是自己 `IndexUpdater::open` 一份——一个
//! 索引同一时刻只能有一个 `IndexWriter`（`updater.rs` 的文档），常驻托盘
//! 程序的实时监听线程本来就持有一份长期存活的 `Arc<Mutex<IndexUpdater>>`，
//! 这几个操作必须复用它，不能另开一个写入端跟它抢锁。CLI/测试等没有常驻
//! 监听的场景可以现开一个 `IndexUpdater::open` 传进来，用完随手 drop。

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::events::{PendingChange, PendingOp};
use crate::meta;
use crate::ocr_queue::OcrQueue;
use crate::updater::IndexUpdater;
use crate::{IndexProgress, IndexStats};

/// 添加根的统计结果，跟 `IndexStats`（全量重建）同一口径：收录/跳过文件数。
#[derive(Debug, Clone, Copy)]
pub struct AddRootStats {
    /// 这个根名下成功收录进索引的文件数。
    pub indexed: usize,
    /// 这个根名下被跳过的文件数（无法抽取或不在收录范围内）。
    pub skipped: usize,
}

/// 移除根的统计结果：从索引里删掉的文档数。
#[derive(Debug, Clone, Copy)]
pub struct RemoveRootStats {
    /// 从索引里删掉的文档数。
    pub removed: usize,
}

/// 添加一个根：不动现有索引，对新根做一次"目录树 upsert"（遍历 + 先删后加，
/// 幂等），完成后把根追加进 meta。不需要进度直播的调用方走这个薄封装。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::Path;
/// use dowse::{IndexUpdater, add_root};
///
/// let index_dir = Path::new("./my-index");
/// let mut updater = IndexUpdater::open(index_dir)?;
/// let stats = add_root(index_dir, Path::new("./more-documents"), &mut updater)?;
/// println!("新根收录 {} 个文件", stats.indexed);
/// # Ok(())
/// # }
/// ```
pub fn add_root(index_dir: &Path, root: &Path, updater: &mut IndexUpdater) -> Result<AddRootStats> {
    add_root_with_progress(index_dir, root, updater, |_| {})
}

/// 同 `add_root`，多一个进度回调，直播这个根的目录树 upsert 进度——设计文档
/// "进度直播复用现有整套"要求这条路径也能像全量重建一样把过程推给前端。
///
/// 顺序不变量（设计文档"边界与失败"）：**先**完成目录树 upsert，**后**把根
/// 写进 meta。半路崩溃时 meta 还不认这批刚写入索引的文档属于任何根，下次
/// 启动对账时会被孤儿清理规则（`reconcile::reconcile_orphans`）当垃圾删掉，
/// 不会留下一个"文档在、根不在"的幽灵状态。
pub fn add_root_with_progress(
    index_dir: &Path,
    root: &Path,
    updater: &mut IndexUpdater,
    on_progress: impl FnMut(IndexProgress),
) -> Result<AddRootStats> {
    let root = root
        .canonicalize()
        .with_context(|| tr!("目录不存在: {}", root.display()))?;

    crate::drives::follow_moved_drives(updater)?;
    // 先做嵌套校验，失败就直接返回，不碰索引——嵌套是一个纯粹基于路径列表
    // 的判断，没必要先把整棵目录树扫一遍才发现选错了目录。
    let existing = meta::registered_roots(index_dir)?;
    meta::assert_no_root_nesting(&existing, &root)?;

    // 复用增量更新器的授权新根 UpsertTree 路径（先删后加、一次 commit），保证这里落进索引的字段
    // 跟实时监听/全量重建完全一致，同时在 append_root 落盘前仍严防联接点越界逃逸。
    let outcome = updater.apply_for_adding_root_with_progress(&root, on_progress)?;

    meta::append_root(index_dir, &root)?;

    Ok(AddRootStats {
        indexed: outcome.upserted,
        skipped: outcome.skipped,
    })
}

/// 增量补扫单个新根：只遍历并收录这个新根名下的文件，**不**碰索引里其它根已有的
/// 文档（对比全量重建 [`crate::rebuild_index`] 会删掉整个索引目录从头再来）。给
/// 多根索引"再加一个文件夹"用——旧根文档原样保留，新根文档逐个 upsert 进来。
///
/// 不需要进度直播的调用方走这个薄封装，真正的实现在
/// [`index_root_incremental_with_progress`]。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::Path;
/// use dowse::{IndexUpdater, index_root_incremental};
///
/// let index_dir = Path::new("./my-index");
/// let mut updater = IndexUpdater::open(index_dir)?;
/// let stats = index_root_incremental(index_dir, Path::new("./more-documents"), &mut updater)?;
/// println!("新根收录 {} 个文件，跳过 {}", stats.indexed, stats.skipped);
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// 目标目录不存在（`canonicalize` 失败）、跟已有根形成父子嵌套、或枚举/建文档/
/// 提交索引失败时返回 `Err`。
pub fn index_root_incremental(
    index_dir: &Path,
    new_root: &Path,
    updater: &mut IndexUpdater,
) -> Result<IndexStats> {
    index_root_incremental_with_progress(index_dir, new_root, updater, |_| {})
}

/// 同 [`index_root_incremental`]，多一个进度回调，每处理 `PROGRESS_INTERVAL` 个
/// 文件（收录 + 跳过一起算）直播一次累计进度——让 CLI 的加根命令能像全量重建
/// 一样打印进度。
///
/// 跟 [`add_root`] 的区别：`add_root` 走增量更新器的 `UpsertTree`（固定 walkdir
/// 遍历）、返回 [`AddRootStats`]；本函数跟全量重建 [`crate::rebuild_index`] 共用
/// 同一套卷能力探测——NTFS + 管理员权限时走 MFT 快速枚举，拿不到就退回 walkdir——
/// 并沿用 [`IndexStats`]（含单列的 `skipped_oversize`）和进度口径，好让加根报告
/// 跟建索引报告长一个样。两者都尊重 active rules 的排除目录 / 追加扩展名 / 体积
/// 上限（排除目录在枚举阶段剪掉，扩展名 / 体积上限在逐文件建文档时判定），都靠
/// "先删后加"保证幂等：对已存在的根重复补扫不会产生重复文档，只是把它的文件重扫
/// 一遍（因此已注册的根重复补扫会被放行，只挡真正的父子嵌套）。
///
/// 顺序不变量（同 [`add_root`]，见其文档 + 设计文档"边界与失败"）：**先**把新根
/// 的文件全部 upsert 进索引、**后**把根写进 meta。半路崩溃时 meta 还不认这批文档
/// 属于任何根，下次启动对账的孤儿清理（[`crate::reconcile_orphans`]）会把它们当
/// 垃圾删掉，不留"文档在、根不在"的幽灵状态。
///
/// 走了 MFT 快车道时，顺带把这个卷的 USN 游标基线补进 meta（只补 meta 里还没有
/// 的卷，见 `meta::register_root_with_cursors`），让下次启动的快车道回放能覆盖
/// 新根；拿不到快车道（非 NTFS / 非管理员）就不写游标，新根下次启动退回
/// walkdir + notify 慢车道对账，两条路径结果一致。补扫完成后 watch/USN 的根集合
/// 天然包含新根——`watch_roots_auto` 每次从 [`crate::registered_roots`] 现读根列表，
/// 不缓存，加根后再起监听就自动带上。
///
/// # Errors
///
/// 同 [`index_root_incremental`]。
pub fn index_root_incremental_with_progress(
    index_dir: &Path,
    new_root: &Path,
    updater: &mut IndexUpdater,
    on_progress: impl FnMut(IndexProgress),
) -> Result<IndexStats> {
    index_root_incremental_with_options_and_progress(
        index_dir,
        new_root,
        None,
        updater,
        on_progress,
    )
}

/// 同 [`index_root_incremental_with_progress`]，可为新根指定独立的 [`crate::RootOptions`]
/// （`.gitignore` 与离线 OCR 开关）；传 `None` 时保留该根已有配置（首次添加则为默认态）。
pub fn index_root_incremental_with_options_and_progress(
    index_dir: &Path,
    new_root: &Path,
    root_opts: Option<meta::RootOptions>,
    updater: &mut IndexUpdater,
    mut on_progress: impl FnMut(IndexProgress),
) -> Result<IndexStats> {
    let start = Instant::now();
    let new_root = new_root
        .canonicalize()
        .with_context(|| tr!("目录不存在: {}", new_root.display()))?;

    crate::drives::follow_moved_drives(updater)?;
    // 先做嵌套校验（纯路径判断），失败就直接返回，不碰索引也不白扫一遍目录树。
    // 允许精确重复（幂等重扫），只挡真正的父子嵌套。
    let existing = meta::registered_roots(index_dir)?;
    meta::assert_no_root_nesting_allow_exact(&existing, &new_root)?;
    crate::drives::ensure_same_drive(index_dir, &new_root)?;

    let effective_opts = root_opts
        .unwrap_or_else(|| meta::root_options_for(index_dir, &new_root).unwrap_or_default());

    // 跟全量重建同一套卷能力探测：NTFS + 管理员权限走 MFT 快速枚举，拿不到就退回
    // walkdir。两条路径产出的文件清单都已按 active rules 的排除目录过滤，下面逐
    // 文件 upsert 感知不到是哪条路径来的（扩展名 / 体积上限在建文档时判定）。
    // active rules 已由 `IndexUpdater::open` 在打开这个索引时加载进进程级全局。
    let rules = crate::rules::active_rules();
    let (files, usn_cursors) = crate::indexer::collect_index_files_with_options_and_progress(
        &new_root,
        index_dir,
        rules,
        effective_opts,
        &mut on_progress,
    );

    let (indexed, skipped, skipped_oversize) = updater
        .upsert_root_files_with_options_and_progress(
            &new_root,
            &files,
            effective_opts,
            on_progress,
        )?;

    // 顺序不变量：upsert 全部落盘后才登记 meta（见函数级文档）。顺带把这次若走了
    // 快车道拿到的 USN 游标基线补进 meta（只补缺失的卷）。已注册的根重复补扫时
    // 这一步不会重复追加根，只做（通常为空操作的）游标合并与根策略持久化。
    meta::register_root_with_cursors_and_options(
        index_dir,
        &new_root,
        usn_cursors,
        Some(effective_opts),
    )?;

    Ok(IndexStats {
        indexed,
        skipped,
        skipped_oversize,
        seconds: start.elapsed().as_secs_f64(),
    })
}

/// 移除一个根：前缀圈选删除该根名下的全部文档，OCR 队列 compact 掉该根的
/// 条目，roots 里移除这一项。`root` 必须是 `registered_roots` 返回值里的
/// 原样一项（不做 canonicalize/存在性校验）——移除本来就要覆盖"根所在目录
/// 已经从磁盘上消失"这种场景，不能要求它此刻还能被 stat 到。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::Path;
/// use dowse::{IndexUpdater, registered_roots, remove_root};
///
/// let index_dir = Path::new("./my-index");
/// let mut updater = IndexUpdater::open(index_dir)?;
/// // 传 registered_roots 返回的原样一项，不要自己 canonicalize。
/// if let Some(root) = registered_roots(index_dir)?.first() {
///     let stats = remove_root(index_dir, root, &mut updater)?;
///     println!("删掉 {} 篇文档", stats.removed);
/// }
/// # Ok(())
/// # }
/// ```
pub fn remove_root(
    index_dir: &Path,
    root: &Path,
    updater: &mut IndexUpdater,
) -> Result<RemoveRootStats> {
    // 顺序不变量：先把根从 meta 移除，再删文档——半路崩溃时残留文档已经
    // 不属于任何注册根，由孤儿清理规则兜底，不会重复计数也不会遗留幽灵根。
    meta::remove_root_from_meta(index_dir, root)?;

    let batch = [PendingChange {
        path: root.to_path_buf(),
        op: PendingOp::RemoveTree,
    }];
    let outcome = updater.apply(&batch)?;

    // OCR 队列跟着瘦身：用移除后的最新根集合裁剪，不让这个根的历史 pending/
    // processed 条目永久堆积（复用 rebuild_index 已有的 compact 逻辑）。
    let remaining = meta::registered_roots(index_dir)?;
    let queue = OcrQueue::for_index_dir(index_dir);
    queue.compact(&remaining);
    queue
        .save()
        .context(crate::i18n::tr_str("保存 OCR 队列状态失败"))?;

    Ok(RemoveRootStats {
        removed: outcome.removed,
    })
}

/// 原地重建单个已注册索引根：复用单事务幂等的增量重扫路径，完整保留该根的
/// [`crate::RootOptions`] 与已识别 [`crate::OcrQueue`] 缓存，并在外接盘离线或中途失败时
/// 绝不丢失已注册根与既有索引文档（RED-IDX-02 / RED-WATCH-04 / RED-OCR-08.1）。
pub fn rebuild_root(
    index_dir: &Path,
    root: &Path,
    updater: &mut IndexUpdater,
) -> Result<AddRootStats> {
    rebuild_root_with_progress(index_dir, root, updater, |_| {})
}

/// 同 [`rebuild_root`]，多一个进度回调，直播单根重建过程。
pub fn rebuild_root_with_progress(
    index_dir: &Path,
    root: &Path,
    updater: &mut IndexUpdater,
    on_progress: impl FnMut(IndexProgress),
) -> Result<AddRootStats> {
    let canonical = root
        .canonicalize()
        .with_context(|| tr!("根目录不存在或当前离线不可达: {}", root.display()))?;

    crate::drives::follow_moved_drives(updater)?;
    let existing = meta::registered_roots(index_dir)?;
    if !meta::is_root_registered(&existing, &canonical) {
        anyhow::bail!(tr!("目录 {} 不是已注册的索引根", root.display()));
    }
    let saved_opts = meta::root_options_for(index_dir, &canonical)?;

    let stats = index_root_incremental_with_options_and_progress(
        index_dir,
        &canonical,
        Some(saved_opts),
        updater,
        on_progress,
    )?;

    // 重建提交成功后再基于完整注册根列表压实一次 OCR 队列（清理该根内已删文件的残留缓存，同时保留离线兄弟根缓存）。
    let all_roots = meta::registered_roots(index_dir)?;
    let queue = OcrQueue::for_index_dir(index_dir);
    queue.compact(&all_roots);
    queue
        .save()
        .context(crate::i18n::tr_str("保存 OCR 队列状态失败"))?;

    Ok(AddRootStats {
        indexed: stats.indexed,
        skipped: stats.skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, content: &str) {
        std::fs::write(dir.join(name), content).unwrap();
    }

    #[test]
    fn add_root_indexes_new_root_without_touching_existing() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A 的内容 apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), "b.md", "根 B 的内容 blueberry");

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = add_root(index_dir.path(), b.path(), &mut updater)?;
        assert_eq!(stats.indexed, 1);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(
            searcher.search("apricot", 10)?.len(),
            1,
            "A 的内容不应受影响"
        );
        assert_eq!(searcher.search("blueberry", 10)?.len(), 1, "B 的内容应可搜");

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 2, "roots 应该追加而不是覆盖");
        Ok(())
    }

    #[test]
    fn add_root_rejects_nested_directory() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "内容");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let nested = a.path().join("sub");
        std::fs::create_dir_all(&nested)?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let err = add_root(index_dir.path(), &nested, &mut updater).expect_err("子目录应该被拒绝");
        assert!(err.to_string().contains("嵌套"));

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 1, "校验失败不应该改动 roots");
        Ok(())
    }

    #[test]
    fn remove_root_deletes_only_that_roots_documents() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A 的内容 apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), "b.md", "根 B 的内容 blueberry");

        let mut updater = IndexUpdater::open(index_dir.path())?;
        add_root(index_dir.path(), b.path(), &mut updater)?;
        let b_canonical = b.path().canonicalize()?;

        let stats = remove_root(index_dir.path(), &b_canonical, &mut updater)?;
        assert_eq!(stats.removed, 1);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("apricot", 10)?.len(), 1, "A 不受影响");
        assert_eq!(searcher.search("blueberry", 10)?.len(), 0, "B 应该被删干净");

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 1);
        Ok(())
    }

    #[test]
    fn index_root_incremental_adds_second_root_without_touching_existing() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A 的内容 apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), "b.md", "根 B 的内容 blueberry");

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = index_root_incremental(index_dir.path(), b.path(), &mut updater)?;
        assert_eq!(stats.indexed, 1);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(
            searcher.search("apricot", 10)?.len(),
            1,
            "旧根 A 的文档应原样保留"
        );
        assert_eq!(
            searcher.search("blueberry", 10)?.len(),
            1,
            "新根 B 的文档应进来"
        );
        assert_eq!(searcher.num_docs(), 2, "总文档数应为 2，无重复");

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 2, "roots 应该追加而不是覆盖");
        Ok(())
    }

    #[test]
    fn index_root_incremental_is_idempotent_on_rescan() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), "b.md", "根 B blueberry");

        let mut updater = IndexUpdater::open(index_dir.path())?;
        index_root_incremental(index_dir.path(), b.path(), &mut updater)?;
        // 同一个根再补扫一遍：先删后加，不应产生重复文档，也不应报"已经是索引根"。
        let stats = index_root_incremental(index_dir.path(), b.path(), &mut updater)?;
        assert_eq!(stats.indexed, 1, "重扫仍然收录同样的 1 篇");
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(
            searcher.search("blueberry", 10)?.len(),
            1,
            "重复补扫不应产生重复文档"
        );
        assert_eq!(searcher.num_docs(), 2, "总文档数仍为 2");

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 2, "重复补扫不应重复登记根");
        Ok(())
    }

    #[test]
    fn index_root_incremental_respects_excluded_dirs() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), "keep.md", "保留 blueberry");
        // node_modules 是默认排除目录，其下的文件不应被补扫收录。
        let nm = b.path().join("node_modules");
        std::fs::create_dir_all(&nm)?;
        std::fs::write(nm.join("skip.md"), "跳过 cranberry")?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = index_root_incremental(index_dir.path(), b.path(), &mut updater)?;
        assert_eq!(stats.indexed, 1, "只应收录 node_modules 之外的 1 篇");
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("blueberry", 10)?.len(), 1);
        assert_eq!(
            searcher.search("cranberry", 10)?.len(),
            0,
            "排除目录里的文件不应进索引"
        );
        Ok(())
    }

    #[test]
    fn index_root_incremental_counts_oversize_skips_separately() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), "normal.txt", "正常内容 blueberry");
        // 用 set_len 造稀疏文件，只撑大小不真写数据（同 indexer.rs 的超限用例）。
        let big = b.path().join("huge.log");
        let f = std::fs::File::create(&big)?;
        f.set_len(crate::rules::IndexRules::default().max_file_bytes() + 1)?;
        drop(f);

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = index_root_incremental(index_dir.path(), b.path(), &mut updater)?;
        assert_eq!(stats.indexed, 1, "只有正常文件应被收录");
        assert_eq!(stats.skipped, 1, "超限文件计入总跳过数");
        assert_eq!(stats.skipped_oversize, 1, "超限文件单独计一份明细");
        Ok(())
    }

    #[test]
    fn index_root_incremental_rejects_nested_directory() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "内容");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let nested = a.path().join("sub");
        std::fs::create_dir_all(&nested)?;

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let err = index_root_incremental(index_dir.path(), &nested, &mut updater)
            .expect_err("子目录应该被拒绝");
        assert!(err.to_string().contains("嵌套"));

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 1, "校验失败不应该改动 roots");
        Ok(())
    }

    #[test]
    fn rebuild_root_reindexes_a_single_root() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A 的初始内容 apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        // 停机期间根 A 下的内容发生了变化（新增一篇），重建单根应该追平。
        write(a.path(), "extra.md", "新增文件 blueberry");
        // remove_root 按 registered_roots() 里的原样值精确匹配（见函数文档），
        // rebuild_index 存的是未经 canonicalize 的 target_dir，这里同样取
        // registered_roots() 的原样值，而不是自己重新 canonicalize 一遍。
        let a_registered = meta::registered_roots(index_dir.path())?
            .into_iter()
            .next()
            .expect("应该已经注册了一个根");

        let mut updater = IndexUpdater::open(index_dir.path())?;
        let stats = rebuild_root(index_dir.path(), &a_registered, &mut updater)?;
        assert_eq!(stats.indexed, 2);
        drop(updater);

        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(searcher.search("apricot", 10)?.len(), 1);
        assert_eq!(searcher.search("blueberry", 10)?.len(), 1);

        let roots = meta::registered_roots(index_dir.path())?;
        assert_eq!(roots.len(), 1, "重建单根不应该改变根的数量");
        Ok(())
    }

    #[test]
    fn rebuild_root_preserves_ocr_cache_root_options_and_aborts_safely_when_offline() -> Result<()>
    {
        let index_dir = tempfile::tempdir()?;
        let a = tempfile::Builder::new().prefix("dowse-a-").tempdir()?;
        write(a.path(), "a.md", "根 A apricot");
        crate::rebuild_index(index_dir.path(), a.path())?;

        let b = tempfile::Builder::new().prefix("dowse-b-").tempdir()?;
        write(b.path(), ".gitignore", "ignored_note.md\n");
        write(b.path(), "ignored_note.md", "gitignore_overridden_token");
        let kept_img = b.path().join("kept.png");
        let gone_img = b.path().join("gone.png");
        std::fs::write(&kept_img, b"fake-kept-png")?;
        std::fs::write(&gone_img, b"fake-gone-png")?;

        let custom_opts = meta::RootOptions {
            respect_gitignore: Some(false),
            ocr_enabled: Some(true),
            ..Default::default()
        };
        let mut updater = IndexUpdater::open(index_dir.path())?;
        index_root_incremental_with_options_and_progress(
            index_dir.path(),
            b.path(),
            Some(custom_opts),
            &mut updater,
            |_| {},
        )?;

        let b_canon = b.path().canonicalize()?;
        let kept_canon = kept_img.canonicalize()?;
        let gone_canon = gone_img.canonicalize()?;
        let (kept_mtime, kept_size) = crate::indexer::file_stat(&kept_canon).unwrap();
        let (gone_mtime, gone_size) = crate::indexer::file_stat(&gone_canon).unwrap();

        // 模拟两张图片均已完成 OCR 识别并缓存在 OcrQueue::processed 中。
        let queue = OcrQueue::for_index_dir(index_dir.path());
        while queue.pop_pending().is_some() {}
        queue.mark_processed(
            kept_canon.clone(),
            kept_mtime,
            kept_size,
            "precious_cached_ocr_text".to_string(),
        );
        queue.mark_processed(
            gone_canon.clone(),
            gone_mtime,
            gone_size,
            "deleted_cached_ocr_text".to_string(),
        );
        queue.save()?;

        // 删掉 gone.png 后执行 rebuild_root：
        // 1) kept.png 必须直接命中 OcrQueue::processed 缓存（正文立即可搜且 pending_len == 0）；
        // 2) gone.png 的陈旧缓存应在提交后的 compact 中被清理；
        // 3) RootOptions (respect_gitignore = Some(false)) 必须原样保留，ignored_note.md 照常可搜。
        std::fs::remove_file(&gone_img)?;
        let stats = rebuild_root(index_dir.path(), &b_canon, &mut updater)?;
        assert_eq!(stats.indexed, 3); // .gitignore + ignored_note.md + kept.png
        assert_eq!(
            queue.pending_len(),
            0,
            "已缓存图片在 rebuild_root 时不得被清空重排"
        );
        assert!(
            queue
                .cached_content(&kept_canon, kept_mtime, kept_size)
                .is_some()
        );
        assert!(
            queue
                .cached_content(&gone_canon, gone_mtime, gone_size)
                .is_none()
        );
        assert_eq!(
            meta::root_options_for(index_dir.path(), &b_canon)?,
            custom_opts,
            "rebuild_root 必须完整保留该根原有的 RootOptions"
        );

        // 模拟外接盘离线（删掉根 B 目录）：rebuild_root 必须直接返回 Err，且不丢根、不删既有索引文档、不抹 OCR 缓存！
        let b_owned = b.keep();
        crate::remove_dir_all_retrying(&b_owned)?;
        assert!(
            rebuild_root(index_dir.path(), &b_canon, &mut updater).is_err(),
            "离线不可达的根调用 rebuild_root 应报错中止"
        );
        drop(updater);

        let roots_after = meta::registered_roots(index_dir.path())?;
        assert_eq!(
            roots_after.len(),
            2,
            "外接盘离线时 rebuild_root 绝不能把根从 meta.json 抹掉"
        );
        assert_eq!(
            meta::root_options_for(index_dir.path(), &b_canon)?,
            custom_opts
        );
        assert_eq!(
            queue
                .cached_content(&kept_canon, kept_mtime, kept_size)
                .as_deref(),
            Some("precious_cached_ocr_text"),
            "离线失败时该根的 OCR 缓存必须完好无损"
        );
        let searcher = crate::Searcher::open(index_dir.path())?;
        assert_eq!(
            searcher.search("precious_cached_ocr_text", 10)?.len(),
            1,
            "离线失败时既有索引文档不得被清空"
        );
        assert_eq!(searcher.search("gitignore_overridden_token", 10)?.len(), 1);
        Ok(())
    }
}
