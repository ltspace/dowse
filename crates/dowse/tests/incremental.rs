//! 增量更新器的集成测试：用真实 tempdir 建索引，实际改/删/重命名文件，
//! 断言搜索结果随之变化。目录整体删除的前缀圈选单独一个用例。

use std::path::Path;

use anyhow::Result;
use dowse::{
    Debouncer, IndexUpdater, OcrQueue, PendingChange, PendingOp, Searcher, WatchEvent,
    rebuild_index,
};

mod common;

/// 建索引用的目标目录名不能带 "." 前缀——walk_index_files 会整棵跳过隐藏目录，
/// 而 tempfile 默认给临时目录起 ".tmpXXXX" 这种名字。
fn target_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("dowse-upd-")
        .tempdir()
        .unwrap()
}

fn upsert(path: &Path) -> PendingChange {
    PendingChange {
        path: path.to_path_buf(),
        op: PendingOp::Upsert,
    }
}

fn remove(path: &Path) -> PendingChange {
    PendingChange {
        path: path.to_path_buf(),
        op: PendingOp::Remove,
    }
}

fn upsert_tree(path: &Path) -> PendingChange {
    PendingChange {
        path: path.to_path_buf(),
        op: PendingOp::UpsertTree,
    }
}

/// 每次断言都开一个新的 Searcher：Searcher 的 reader 虽然会在 commit 后自动重载，
/// 但重载有微小延迟，测试里直接开新的最稳妥、无时序假设。
fn count_hits(index_dir: &Path, query: &str) -> usize {
    let searcher = Searcher::open(index_dir).unwrap();
    searcher.search(query, 50).unwrap().len()
}

#[test]
fn modify_file_updates_searchable_content() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();
    let file = target.path().join("note.md");
    std::fs::write(&file, "最初的内容讲的是苹果")?;

    rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(count_hits(index_dir.path(), "苹果"), 1, "初始内容应能搜到");
    assert_eq!(count_hits(index_dir.path(), "香蕉"), 0);

    // 改内容，走增量更新
    std::fs::write(&file, "改过之后讲的是香蕉")?;
    let mut updater = IndexUpdater::open(index_dir.path())?;
    let outcome = updater.apply(&[upsert(&file)])?;
    assert_eq!(outcome.upserted, 1);

    assert_eq!(count_hits(index_dir.path(), "香蕉"), 1, "新内容应能搜到");
    assert_eq!(count_hits(index_dir.path(), "苹果"), 0, "旧内容应搜不到");

    drop(updater);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}

#[test]
fn delete_file_removes_it_from_index() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();
    let file = target.path().join("doomed.md");
    std::fs::write(&file, "待删除的文档独有词汇 zzqq")?;

    rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(count_hits(index_dir.path(), "zzqq"), 1);

    std::fs::remove_file(&file)?;
    let mut updater = IndexUpdater::open(index_dir.path())?;
    let outcome = updater.apply(&[remove(&file)])?;
    assert_eq!(outcome.removed, 1);

    assert_eq!(count_hits(index_dir.path(), "zzqq"), 0, "删除后应搜不到");

    drop(updater);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}

#[test]
fn rename_file_old_name_gone_new_name_and_content_searchable() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();
    let old = target.path().join("oldname.md");
    let new = target.path().join("newname.md");
    std::fs::write(&old, "改名测试的正文内容 mango")?;

    rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(
        count_hits(index_dir.path(), "oldname"),
        1,
        "旧文件名应能搜到"
    );

    // 物理改名，再按"删旧名 + 加新名"落进索引
    std::fs::rename(&old, &new)?;
    let mut updater = IndexUpdater::open(index_dir.path())?;
    updater.apply(&[remove(&old), upsert(&new)])?;

    assert_eq!(
        count_hits(index_dir.path(), "oldname"),
        0,
        "旧文件名应搜不到"
    );
    assert_eq!(
        count_hits(index_dir.path(), "newname"),
        1,
        "新文件名应能搜到"
    );
    assert_eq!(count_hits(index_dir.path(), "mango"), 1, "正文内容照常命中");

    drop(updater);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}

#[test]
fn remove_tree_prefix_deletes_whole_subdirectory() -> Result<()> {
    common::force_slow_lane_for_tests();

    // 目录整体删除的前缀圈选：sub 下的都删掉，兄弟目录 sub2 和顶层文件不受影响。
    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    let sub = target.path().join("sub");
    let sub2 = target.path().join("sub2");
    std::fs::create_dir(&sub)?;
    std::fs::create_dir(&sub2)?;
    std::fs::write(sub.join("a.md"), "子目录文件甲 alpha")?;
    std::fs::write(sub.join("b.md"), "子目录文件乙 alpha")?;
    std::fs::write(sub2.join("c.md"), "兄弟目录文件丙 alpha")?;
    std::fs::write(target.path().join("top.md"), "顶层文件 alpha")?;

    rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(
        count_hits(index_dir.path(), "alpha"),
        4,
        "初始四篇都含 alpha"
    );

    // 前缀圈选删除整个 sub 目录（updater 内部用 term 范围查询，不逐文件比对）
    let mut updater = IndexUpdater::open(index_dir.path())?;
    let outcome = updater.apply(&[PendingChange {
        path: sub.clone(),
        op: PendingOp::RemoveTree,
    }])?;
    assert_eq!(outcome.removed, 2, "应恰好圈选删掉 sub 下的两篇");

    assert_eq!(
        count_hits(index_dir.path(), "alpha"),
        2,
        "删完 sub 只剩兄弟目录和顶层两篇"
    );
    // 兄弟目录 sub2 不能被误删（前缀末尾补分隔符的意义）
    assert_eq!(
        count_hits(index_dir.path(), "丙"),
        1,
        "兄弟目录 sub2 不受影响"
    );
    assert_eq!(count_hits(index_dir.path(), "顶层"), 1, "顶层文件不受影响");
    assert_eq!(count_hits(index_dir.path(), "甲"), 0, "sub 下文件已删");

    drop(updater);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}

/// 目录整体新增/移入的展开：notify 回调线程只发一个 UpsertTree 标记（不带
/// 展开后的文件列表），真正"这个目录下有哪些文件"的 walk 挪到消费侧
/// （`IndexUpdater::apply`）做——这里直接构造 UpsertTree 变更验证展开结果，
/// 不依赖真实的 notify 事件触发时序。
#[test]
fn upsert_tree_expands_directory_into_every_file_inside() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    // 先建一个空索引（没有任何文件），模拟"目录是之后才整体移入监听范围的"。
    rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(count_hits(index_dir.path(), "watermelon"), 0);

    let moved_in = target.path().join("moved-in");
    std::fs::create_dir(&moved_in)?;
    std::fs::write(moved_in.join("a.md"), "子文件甲 watermelon")?;
    std::fs::write(moved_in.join("b.md"), "子文件乙 watermelon")?;
    std::fs::create_dir(moved_in.join("nested"))?;
    std::fs::write(
        moved_in.join("nested").join("c.md"),
        "嵌套子文件 watermelon",
    )?;

    let mut updater = IndexUpdater::open(index_dir.path())?;
    let outcome = updater.apply(&[upsert_tree(&moved_in)])?;
    assert_eq!(
        outcome.upserted, 3,
        "目录下三个文件（含嵌套）都应被展开收录"
    );

    assert_eq!(
        count_hits(index_dir.path(), "watermelon"),
        3,
        "整个移入目录下的文件都应变为可搜索"
    );

    drop(updater);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}

#[test]
fn upsert_tree_purges_deleted_subfiles_while_preserving_ocr_processed_cache() -> Result<()> {
    common::force_slow_lane_for_tests();

    let sandbox = tempfile::tempdir()?;
    let index_dir = sandbox.path().join("idx");
    let target = target_dir();
    let dir = target.path().join("pkg");
    std::fs::create_dir_all(&dir)?;
    let old_file = dir.join("obsolete.md");
    let kept_file = dir.join("kept.md");
    let kept_img = dir.join("diagram.png");
    let vanished_img = dir.join("vanished.png");
    std::fs::write(&old_file, "obsolete_subfile_ghost_111")?;
    std::fs::write(&kept_file, "kept_subfile_content_222")?;
    std::fs::write(&kept_img, b"unchanged-diagram-png-bytes")?;
    std::fs::write(&vanished_img, b"vanished-pending-png-bytes")?;

    rebuild_index(&index_dir, target.path())?;

    // 将 diagram.png 的 pending 条目升级为已识别的 processed 缓存，保留 vanished.png 在 pending：
    let queue_file = sandbox.path().join("idx-ocr-queue.json");
    let mut qjson: serde_json::Value = serde_json::from_slice(&std::fs::read(&queue_file)?)?;
    let img_key = kept_img.canonicalize()?.to_string_lossy().into_owned();
    let stat = qjson["pending"]
        .as_object_mut()
        .unwrap()
        .remove(&img_key)
        .expect("diagram.png 应在初始 pending 中");
    qjson["processed"][&img_key] = serde_json::json!({
        "mtime": stat["mtime"],
        "size": stat["size"],
        "content": "cached_diagram_ocr_hit_777",
        "outcome": "ok"
    });
    std::fs::write(&queue_file, serde_json::to_vec(&qjson)?)?;
    OcrQueue::evict(&index_dir);

    // 模拟 500ms 内原子替换目录：obsolete.md 和 vanished.png 被删，新增 fresh.md，diagram.png 未变：
    std::fs::remove_file(&old_file)?;
    std::fs::remove_file(&vanished_img)?;
    std::fs::write(dir.join("fresh.md"), "fresh_atomic_replacement_333")?;

    let mut updater = IndexUpdater::open(&index_dir)?;
    let outcome = updater.apply(&[upsert_tree(&dir.canonicalize()?)])?;
    assert_eq!(outcome.upserted, 3, "kept.md + fresh.md + diagram.png");
    drop(updater);

    assert_eq!(
        count_hits(&index_dir, "obsolete_subfile_ghost_111"),
        0,
        "UpsertTree 必须先 delete_tree 清除原子替换目录后已删除的旧子文件"
    );
    assert_eq!(count_hits(&index_dir, "kept_subfile_content_222"), 1);
    assert_eq!(count_hits(&index_dir, "fresh_atomic_replacement_333"), 1);
    assert_eq!(
        count_hits(&index_dir, "cached_diagram_ocr_hit_777"),
        1,
        "未变更图片在 UpsertTree 重扫时应直接命中 OcrQueue::processed 缓存而不被抹除"
    );
    assert_eq!(
        OcrQueue::for_index_dir(&index_dir).pending_len(),
        0,
        "已消失旧子图片的 pending 项应被取消，且命中缓存的图片无需重复入队"
    );

    common::close_tempdir_retrying(sandbox);
    common::close_tempdir_retrying(target);
    Ok(())
}

#[test]
fn replace_tree_with_file_in_debounce_window_eliminates_former_directory_ghosts() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();
    // 目录名带可抽取文本扩展名（如 `foo.md/` 目录被删并替换为同名 `foo.md` 普通文件，或 `Makefile/` -> `Makefile`）
    let foo_path = target.path().join("foo.md");
    std::fs::create_dir_all(&foo_path)?;
    std::fs::write(foo_path.join("bar.rs"), "fn ghost_subfile_bar_901() {}")?;
    std::fs::write(foo_path.join("pic.png"), b"ghost-sub-png")?;

    rebuild_index(index_dir.path(), target.path())?;
    let target_canon = target.path().canonicalize()?;
    let foo_canon = target_canon.join("foo.md");
    assert_eq!(count_hits(index_dir.path(), "ghost_subfile_bar_901"), 1);
    assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 1);

    // 模拟 500ms 内 `rm -rf foo.md && echo "..." > foo.md`（目录变同名普通文本文件）：
    dowse::remove_dir_all_retrying(&foo_path)?;
    std::fs::write(&foo_path, "plain_regular_file_foo_902")?;

    let mut debouncer = Debouncer::new(vec![target_canon]);
    debouncer.push(WatchEvent::RemoveDir(foo_canon.clone()));
    debouncer.push(WatchEvent::Upsert(foo_canon.clone()));
    let batch = debouncer.drain();
    assert_eq!(
        batch,
        vec![PendingChange {
            path: foo_canon,
            op: PendingOp::ReplaceTreeWithFile,
        }]
    );

    let mut updater = IndexUpdater::open(index_dir.path())?;
    updater.apply(&batch)?;
    drop(updater);

    assert_eq!(
        count_hits(index_dir.path(), "ghost_subfile_bar_901"),
        0,
        "旧目录 foo/bar.rs 必须被彻底清理，零幽灵残留"
    );
    assert_eq!(
        OcrQueue::for_index_dir(index_dir.path()).pending_len(),
        0,
        "旧目录 foo/pic.png 的 OCR 待识别项也必须同步清理"
    );
    assert_eq!(
        count_hits(index_dir.path(), "plain_regular_file_foo_902"),
        1,
        "同名新普通文件 foo 应正常入库可搜"
    );

    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}
