//! OCR 管线端到端集成测试：生成一张带哨兵词的 PNG，走完整的
//! "全量建索引 → OCR 队列 → 搜索" 链路，断言哨兵词可搜到。
//!
//! CI 护栏：GitHub Actions 的 windows-latest 镜像不一定装了中文语言包（甚至可能
//! 一个 OCR 语言包都没有），所以测试开头先探测 `dowse::is_available()`，
//! 不可用就跳过并打印原因，不让 CI 变红——这是设计文档要求的降级路径本身
//! （"系统无任何 OCR 语言包...管线整体停用...不报错不崩溃"）在测试环境里的镜像。
//!
//! 哨兵词用纯 ASCII 字母数字串而不是中文：中文 OCR 存在已知的系统性拆字误差
//! （见设计文档"验证结论回放"，池→氵也 一类），用中文哨兵词做精确匹配断言在
//! CI 上会偶发抖动。纯 ASCII 场景识别率接近 100%，用它做硬断言，同时图片里
//! 也放一行中文，走一遍双形态清洗的真实路径（不做精确断言，只要求整个链路不炸）。

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

mod common;

/// 轮询上限：见下面 `ocr_restart_recognized_sentinels_are_searchable` 的
/// 排障记录——两个 worker 并发处理两张图片时，索引提交到能被一个全新打开的
/// `Searcher` 读到之间偶发有 CI 才会撞上的短暂延迟，这条测试原来直接开
/// `Searcher::open` 后立即断言，是本仓库里唯一一处对"刚写完的索引"不走轮询
/// 就下断言的地方（e2e_watch.rs/ntfs_fast_path.rs 对同类断言全部走的是
/// wait_until 轮询）。跟那两个文件用同一个套路补上，不改断言本身要验的东西。
const SEARCH_VISIBLE_TIMEOUT: Duration = Duration::from_secs(15);

/// 反复开只读 Searcher 搜 query，直到命中数满足 predicate 或超时。
fn wait_until_searchable(index_dir: &Path, query: &str, predicate: impl Fn(usize) -> bool) -> bool {
    let start = Instant::now();
    loop {
        if let Ok(searcher) = dowse::Searcher::open(index_dir)
            && let Ok(hits) = searcher.search(query, 10)
            && predicate(hits.len())
        {
            return true;
        }
        if start.elapsed() > SEARCH_VISIBLE_TIMEOUT {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

// 纯小写字母数字、不含分隔符——跟 searcher.rs 测试里 "zzzsentinelprobe888" 同一个
// 套路：jieba 分词器会把这样一整串 ASCII 当成单个 token，搜索时不用担心被切碎。
//
// 字母/数字交界处特意避开小写 l 紧跟数字的写法（比如 "sentinel8842" 的
// l8 交界）——实测 Windows OCR 会把这种交界的 l 认成数字 1
// （"sentinel8842" 被识别成 "sentine18842"），这是 OCR 本身对西文的正常误差，
// 不是管线的 bug，只是不适合拿来做精确匹配断言，换一个交界处没有歧义字符的词。
const SENTINEL: &str = "dowsemagictoken7391";

// 断点续传测试（下面 ocr_queue_survives_restart_and_resumes_pending_work）需要
// 两个互不相同的哨兵词，分别标记两张图片各自的识别结果有没有落到对应文档。
// 早期实现是给同一个哨兵词加数字后缀区分（"...x0" / "...x1"），CI 上的 Windows
// OCR 会把结尾的 "0" 认成字母 "O"，识别结果变成 "...xO"，跟查询字面量 "...x0"
// 永远对不上——识别出来的字节数（21 字节）跟预期完全一样，从字节数上完全看不
// 出问题，只有比对识别原文才能看出差一个字符。这是本机跑用的 OCR 版本和 CI
// 镜像 OCR 版本对 0/O 的识别差异，不是索引或并发问题。换成两个纯字母、不含
// 数字、也避开 0/O、1/l/I 这类易混字形的词，从根上避开这一类识别误差。
const SENTINEL_SHOT0: &str = "dowsemagictokenquokka";
const SENTINEL_SHOT1: &str = "dowsemagictokenwombat";

fn generate_test_image(path: &Path, sentinel: &str) -> Result<()> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("make_ocr_test_image.ps1");

    let status = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-Path")
        .arg(path)
        .arg("-Sentinel")
        .arg(sentinel)
        .status()
        .context("拉起 powershell 生成测试图片失败")?;

    anyhow::ensure!(status.success(), "make_ocr_test_image.ps1 执行失败");
    anyhow::ensure!(
        path.exists(),
        "测试图片生成后文件不存在: {}",
        path.display()
    );
    Ok(())
}

#[test]
fn images_with_sentinel_text_become_searchable_after_ocr() -> Result<()> {
    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!(
            "跳过 images_with_sentinel_text_become_searchable_after_ocr：\
             本机没有检测到可用的 OCR 语言包（常见于 CI 的 windows-latest 镜像未装语言包）"
        );
        return Ok(());
    }

    let index_dir = tempfile::tempdir()?;
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-test-")
        .tempdir()?;

    let img_path = target_dir.path().join("screenshot.png");
    generate_test_image(&img_path, SENTINEL)?;

    // 也顺手扔一篇普通文本文件进去，验证"文本先行可搜"没有被 OCR 分支破坏。
    std::fs::write(
        target_dir.path().join("note.md"),
        "普通文本文件，跟 OCR 无关",
    )?;

    let stats = dowse::rebuild_index(index_dir.path(), target_dir.path())?;
    // 全量重建阶段图片只落占位文档（内容为空），文本文件正常收录；两者都算 indexed。
    assert_eq!(
        stats.indexed, 2,
        "文本文件 + 图片占位文档，rebuild 阶段应收录 2 篇"
    );

    // 图片这时候应该已经可以按文件名搜到（占位符阶段），但正文还搜不到哨兵词。
    {
        let searcher = dowse::Searcher::open(index_dir.path())?;
        let by_name = searcher.search("screenshot", 10)?;
        assert!(
            !by_name.is_empty(),
            "OCR 完成前，图片应该已经能按文件名搜到"
        );
    }

    let drain_stats = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert!(
        drain_stats.available,
        "上面已经探测过 is_available()，这里不该是 false"
    );
    assert_eq!(drain_stats.processed, 1, "应该正好处理了那一张截图");

    let searcher = dowse::Searcher::open(index_dir.path())?;
    let hits = searcher.search(SENTINEL, 10)?;
    assert!(!hits.is_empty(), "OCR 完成后应该能搜到哨兵词，实际没有命中");
    assert!(
        hits.iter().any(|h| h.path.ends_with("screenshot.png")),
        "命中的应该是截图文件本身: {:?}",
        hits.iter().map(|h| &h.path).collect::<Vec<_>>()
    );

    // 普通文本文件不受影响，照常可搜。
    let text_hits = searcher.search("普通文本文件", 10)?;
    assert!(!text_hits.is_empty(), "文本文件的索引不应该被 OCR 分支影响");

    // 显式 drop 掉持有索引句柄的 Searcher，再走重试退避删临时目录。
    drop(searcher);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}

/// 断点续传的队列/重启逻辑：先建索引让图片入队但不处理，模拟"进程在 OCR 队列
/// 半程时退出"；重新打开一次 IndexUpdater（模拟"再启动"）之后，drain_ocr_queue
/// 应该能把剩下的队列跑完，而不是从头重来——第二次 drain 的 processed==0 间接
/// 验证没有重复识别（重复识别同一张图会让计数超过图片总数）。
///
/// 这部分只验队列/持久化逻辑，不依赖 OCR 识别精度，所以**不 ignore**：没装 OCR
/// 语言包时靠开头的 is_available() 守卫安静跳过（no-op），装了就在 CI 里如常跑。
#[test]
fn ocr_queue_resumes_pending_work_without_reprocessing() -> Result<()> {
    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!(
            "跳过 ocr_queue_resumes_pending_work_without_reprocessing：\
             本机没有检测到可用的 OCR 语言包"
        );
        return Ok(());
    }

    let index_dir = tempfile::tempdir()?;
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-restart-")
        .tempdir()?;

    let shot_sentinels = [SENTINEL_SHOT0, SENTINEL_SHOT1];
    for (i, sentinel) in shot_sentinels.iter().enumerate() {
        let path = target_dir.path().join(format!("shot{i}.png"));
        generate_test_image(&path, sentinel)?;
    }

    // rebuild_index 只负责入队，不处理——模拟"程序在队列还没消化完就退出"。
    dowse::rebuild_index(index_dir.path(), target_dir.path())?;

    // "重启"：drain_ocr_queue 内部会重新 IndexUpdater::open 一次写入端。
    let stats = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert_eq!(stats.processed, 2, "两张图片都应该被处理，一张都不该漏");

    // 再跑一次：队列应该已经空了，不会把同样两张图重新识别一遍。
    let second_pass = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert_eq!(second_pass.processed, 0, "队列应已清空，不该重复处理");

    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}

/// 断点续传的识别结果落地：队列跑完后，断言两张合成图各自的哨兵词都能搜到。
///
/// 这条断言依赖 Windows OCR 对渲染文字的识别精度——不同机器/语言包版本对个别
/// 字形（如 quokka 里的字母组合）识别有系统性差异，会让这条精确匹配断言偶发
/// 失败（见文件头注释记录的 0/O、l/1 一类误差）。所以单独标 ignore，避免这类
/// 环境相关抖动污染 `cargo test`；需要时用 `cargo test -- --ignored` 手动跑。
#[ignore = "依赖 OCR 对合成图片的识别精度，环境相关，用 --ignored 手动触发"]
#[test]
fn ocr_restart_recognized_sentinels_are_searchable() -> Result<()> {
    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!(
            "跳过 ocr_restart_recognized_sentinels_are_searchable：\
             本机没有检测到可用的 OCR 语言包"
        );
        return Ok(());
    }

    let index_dir = tempfile::tempdir()?;
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-restart-")
        .tempdir()?;

    let shot_sentinels = [SENTINEL_SHOT0, SENTINEL_SHOT1];
    for (i, sentinel) in shot_sentinels.iter().enumerate() {
        let path = target_dir.path().join(format!("shot{i}.png"));
        generate_test_image(&path, sentinel)?;
    }

    // 入队后一次性把队列跑完，再校验识别结果落到了对应文档上。
    dowse::rebuild_index(index_dir.path(), target_dir.path())?;
    dowse::drain_ocr_queue(index_dir.path(), 2)?;

    for (i, sentinel) in shot_sentinels.iter().enumerate() {
        assert!(
            wait_until_searchable(index_dir.path(), sentinel, |n| n > 0),
            "第 {i} 张图片的哨兵词应该能搜到"
        );
    }

    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}

/// Issue #72 回归：隐藏目录 + 带 Windows `FILE_ATTRIBUTE_HIDDEN` 属性的图片必须能完成 OCR，
/// 且识别出的正文可搜（旧版 `StorageFile::GetFileFromPathAsync` 会报 0x80070005）。
#[cfg(windows)]
#[test]
fn hidden_image_in_hidden_folder_is_ocr_indexed() -> Result<()> {
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
    use windows::core::HSTRING;

    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!("跳过 hidden_image_in_hidden_folder_is_ocr_indexed：本机没有可用的 OCR 语言包");
        return Ok(());
    }

    let index_dir = tempfile::tempdir()?;
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-hidden-")
        .tempdir()?;
    let hidden_dir = target_dir.path().join("hidden-folder");
    std::fs::create_dir_all(&hidden_dir)?;
    let img_path = hidden_dir.join("hidden-shot.png");
    generate_test_image(&img_path, SENTINEL)?;

    unsafe {
        SetFileAttributesW(
            &HSTRING::from(hidden_dir.as_os_str()),
            FILE_ATTRIBUTE_HIDDEN,
        )?;
        SetFileAttributesW(&HSTRING::from(img_path.as_os_str()), FILE_ATTRIBUTE_HIDDEN)?;
    }

    dowse::rebuild_index(index_dir.path(), target_dir.path())?;
    let drain_stats = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert_eq!(drain_stats.processed, 1, "隐藏图片应成功完成 OCR");
    assert_eq!(drain_stats.failed, 0, "隐藏图片不应记为失败");

    assert!(
        wait_until_searchable(index_dir.path(), SENTINEL, |n| n > 0),
        "隐藏目录内的隐藏图片应能按 OCR 文字搜到"
    );

    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}

/// Issue #72 回归：OCR 读取/解码失败不应记成"成功空文本"封死后续重建；
/// 当次排空不会死循环，修复后重建应能重新识别并搜到正文。
#[test]
fn failed_ocr_does_not_poison_rebuild_cache() -> Result<()> {
    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!("跳过 failed_ocr_does_not_poison_rebuild_cache：本机没有可用的 OCR 语言包");
        return Ok(());
    }

    let index_dir = tempfile::tempdir()?;
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-failed-cache-")
        .tempdir()?;
    let img_path = target_dir.path().join("recoverable.png");
    std::fs::write(&img_path, b"corrupt-png-bytes")?;

    dowse::rebuild_index(index_dir.path(), target_dir.path())?;
    let first_drain = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert_eq!(first_drain.processed, 0, "损坏图片不应计为识别成功");
    assert_eq!(first_drain.failed, 1, "损坏图片应计为识别失败");

    // 紧接着再 drain 一次：失败图片不能被放回 pending 造成死循环。
    let immediate_retry = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert_eq!(immediate_retry.processed, 0);
    assert_eq!(immediate_retry.failed, 0);

    // 换成合法图片后再重建（即使不换路径），必须重新进入 OCR 并搜到哨兵词。
    generate_test_image(&img_path, SENTINEL)?;
    dowse::rebuild_index(index_dir.path(), target_dir.path())?;
    let second_drain = dowse::drain_ocr_queue(index_dir.path(), 2)?;
    assert_eq!(second_drain.processed, 1, "修复后重建应重新 OCR 并成功");
    assert_eq!(second_drain.failed, 0);

    assert!(
        wait_until_searchable(index_dir.path(), SENTINEL, |n| n > 0),
        "修复后重建的图片应可按 OCR 正文搜到"
    );

    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}

/// Issue #72 回归：升级前 v1.2.1 遗留的空内容缓存（无 cache_version）在加载时应自动失效，
/// 即使图片 mtime/size 与旧缓存完全一致，重建/排空后也能恢复搜索。
#[test]
fn legacy_empty_ocr_cache_recovers_without_stat_change() -> Result<()> {
    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!(
            "跳过 legacy_empty_ocr_cache_recovers_without_stat_change：本机没有可用的 OCR 语言包"
        );
        return Ok(());
    }

    let sandbox = tempfile::tempdir()?;
    let index_dir = sandbox.path().join("index");
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-legacy-")
        .tempdir()?;
    let img_path = target_dir.path().join("legacy-poisoned.png");
    generate_test_image(&img_path, SENTINEL)?;

    // 先手动写入一份 v1.2.1 格式的脏缓存：mtime/size 与磁盘文件完全一致，content 为 ""。
    let meta = std::fs::metadata(&img_path)?;
    let mtime = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64;
    let size = meta.len();
    let legacy_queue_path = sandbox.path().join("index-ocr-queue.json");
    let legacy_json = serde_json::json!({
        "pending": {},
        "processed": {
            img_path.to_string_lossy().to_string(): {
                "mtime": mtime,
                "size": size,
                "content": ""
            }
        }
    });
    std::fs::write(&legacy_queue_path, serde_json::to_vec(&legacy_json)?)?;

    // 在该索引目录首次加载 OcrQueue 时，旧版空缓存必须失效并允许重新识别。
    dowse::rebuild_index(&index_dir, target_dir.path())?;
    let drain_stats = dowse::drain_ocr_queue(&index_dir, 2)?;
    assert_eq!(drain_stats.processed, 1, "旧版空缓存应失效并重新识别");
    assert_eq!(drain_stats.failed, 0);

    assert!(
        wait_until_searchable(&index_dir, SENTINEL, |n| n > 0),
        "旧版脏缓存恢复后应能按正文搜到哨兵词"
    );

    common::close_tempdir_retrying(sandbox);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}

/// Issue #72 回归：升级前 v1.2.1 已经建好占位文档但写入了脏空缓存（`pending: {}`），
/// 升级后哪怕用户不手动重建、仅正常启动跑 OCR 队列，也能自动把旧空缓存重排并恢复正文检索。
#[test]
fn legacy_empty_ocr_cache_recovers_on_startup_without_rebuild() -> Result<()> {
    common::force_slow_lane_for_tests();

    if !dowse::is_available() {
        eprintln!(
            "跳过 legacy_empty_ocr_cache_recovers_on_startup_without_rebuild：本机没有可用的 OCR 语言包"
        );
        return Ok(());
    }

    let sandbox = tempfile::tempdir()?;
    let seed_index = sandbox.path().join("seed-index");
    let upgraded_index = sandbox.path().join("upgraded-index");
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-ocr-upgrade-")
        .tempdir()?;
    let img_path = target_dir.path().join("already-indexed-placeholder.png");
    generate_test_image(&img_path, SENTINEL)?;

    // 用 seed_index 造出"已建好图片占位文档（正文为空）"的磁盘索引。
    dowse::rebuild_index(&seed_index, target_dir.path())?;

    // 复制到全新目录 upgraded_index（避开进程内 OcrQueue 单例缓存），
    // 再手写一份 v1.2.1 遗留格式的脏缓存：pending 为空，processed 记了空 content。
    std::fs::create_dir_all(&upgraded_index)?;
    for entry in std::fs::read_dir(&seed_index)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), upgraded_index.join(entry.file_name()))?;
        }
    }
    std::fs::copy(
        sandbox.path().join("seed-index-meta.json"),
        sandbox.path().join("upgraded-index-meta.json"),
    )?;

    let meta = std::fs::metadata(&img_path)?;
    let mtime = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64;
    let size = meta.len();
    let legacy_json = serde_json::json!({
        "pending": {},
        "processed": {
            img_path.to_string_lossy().to_string(): {
                "mtime": mtime,
                "size": size,
                "content": ""
            }
        }
    });
    std::fs::write(
        sandbox.path().join("upgraded-index-ocr-queue.json"),
        serde_json::to_vec(&legacy_json)?,
    )?;

    // 不调 rebuild_index，直接跑队列（等价于升级后正常启动 WatchController / OcrPipeline）。
    let drain_stats = dowse::drain_ocr_queue(&upgraded_index, 2)?;
    assert_eq!(drain_stats.processed, 1, "不重建也应自动把旧空缓存重新 OCR");
    assert_eq!(drain_stats.failed, 0);

    assert!(
        wait_until_searchable(&upgraded_index, SENTINEL, |n| n > 0),
        "不重建恢复后应能直接搜到图片内文字"
    );

    common::close_tempdir_retrying(sandbox);
    common::close_tempdir_retrying(target_dir);
    Ok(())
}
