//! 端到端验证（真实执行，不是纸面推导）：
//! tempdir 建索引 → 用真实的 NotifyEventSource 挂上常驻监听 → 实际写/删/重命名文件
//! → 轮询搜索直到状态变化，记录"写入到可搜索"等实测耗时并与 3s 预算对比。
//!
//! 跑法：`cargo test -p dowse --test e2e_watch -- --nocapture`，耗时数字会打到
//! 标准输出。（文件名用 e2e_watch 而非含 update 的名字，避开 Windows 把
//! update/install 类可执行文件当安装程序要求 UAC 提权的坑。）

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use dowse::{IndexUpdater, NotifyEventSource, Searcher, rebuild_index, run_watch};

mod common;

/// 单文件修改到可搜索的性能预算：< 3s（含 500ms 防抖）。这条预算只在本地
/// 验证——CI 共享跑机的 I/O/调度抖动没法保证 3s 内完成，跑机繁忙时曾经
/// 超时炸过（GitHub Actions run 29163364914）。CI 环境下跳过预算断言，
/// 只保留下面的功能性断言（最终可搜/删除后搜不到/重命名生效）。
const BUDGET: Duration = Duration::from_secs(3);
/// 轮询上限：给"功能最终是否生效"用，要远松于 BUDGET——CI 共享跑机偶尔
/// 会慢到 15s 都不够，之前用 15s 就是随机超时的根源，放宽到 30s。这个
/// 上限不代表性能预算，只是"再等下去就该判失败了"的兜底。
///
/// 30s 后来在 CI 上又炸过一次（run 29173139308，重命名新名字那一步）：这个
/// 测试自己的 `rebuild_index` 在 CI 的系统盘（管理员权限 + NTFS，触发 MFT
/// 快速枚举整卷 C:，~130 万条记录）上就要吃掉 30s 量级（见
/// tests/ntfs_fast_path.rs 模块文档的排障记录），把跑机进一步拖慢，导致
/// 紧接着的 notify 事件传播/防抖/commit 偶尔也需要更久。再放宽到 60s。
const POLL_TIMEOUT: Duration = Duration::from_secs(60);

/// CI 环境下（GitHub Actions 默认设了 `CI=true`）跳过严格的延迟预算断言，
/// 只用于人读的耗时数字打印时标注清楚这条判断为什么被跳过。
fn running_in_ci() -> bool {
    std::env::var("CI").is_ok()
}

fn target_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("dowse-e2e-")
        .tempdir()
        .unwrap()
}

/// 反复开只读 Searcher 搜 query，直到命中数满足 predicate 或超时。返回耗时。
fn wait_until(
    index_dir: &Path,
    query: &str,
    predicate: impl Fn(usize) -> bool,
) -> Option<Duration> {
    let start = Instant::now();
    loop {
        // 每轮开新的 Searcher：reader 提交后自动重载有微小延迟，开新的最稳。
        if let Ok(searcher) = Searcher::open(index_dir)
            && let Ok(hits) = searcher.search(query, 50)
            && predicate(hits.len())
        {
            return Some(start.elapsed());
        }
        if start.elapsed() > POLL_TIMEOUT {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn end_to_end_watch_add_delete_rename_latency() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    // 先放一个初始文件并全量建索引，让监听有个已存在的索引可写。
    std::fs::write(target.path().join("seed.md"), "种子文件 seedword")?;
    rebuild_index(index_dir.path(), target.path())?;

    // —— 启动常驻监听（真实 NotifyEventSource + run_watch，在后台线程跑）——
    let updater = Arc::new(Mutex::new(IndexUpdater::open(index_dir.path())?));
    let stop = Arc::new(AtomicBool::new(false));
    let roots = vec![target.path().to_path_buf()];
    let watch_handle = {
        let updater = updater.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let _ = run_watch(NotifyEventSource, &roots, updater, stop, |p| {
                if std::env::var("E2E_DEBUG").is_ok() {
                    eprintln!("[watch] {p:?}");
                }
            });
        })
    };
    // 给 notify 一点时间把 watch 挂上（否则最早的写入可能漏掉）。
    std::thread::sleep(Duration::from_millis(300));

    // —— 1) 新增文件：写入 → 可搜索 ——
    let added = target.path().join("added.md");
    std::fs::write(&added, "新增文件内容 freshpineapple")?;
    let t_add = wait_until(index_dir.path(), "freshpineapple", |n| n == 1)
        .expect("新增文件应在轮询超时内变为可搜索");

    // —— 2) 删除文件：删除 → 搜不到 ——
    std::fs::remove_file(&added)?;
    let t_del = wait_until(index_dir.path(), "freshpineapple", |n| n == 0)
        .expect("删除文件应在轮询超时内从索引消失");

    // —— 3) 重命名：旧名搜不到、新名能搜到（内容照常命中）——
    let old = target.path().join("beforerename.md");
    std::fs::write(&old, "改名前的正文 grapefruitword")?;
    wait_until(index_dir.path(), "beforerename", |n| n == 1).expect("改名前文件应先可搜到");
    let new = target.path().join("afterrename.md");
    std::fs::rename(&old, &new)?;
    let t_rename_new =
        wait_until(index_dir.path(), "afterrename", |n| n == 1).expect("改名后新名字应变为可搜索");
    let t_rename_old =
        wait_until(index_dir.path(), "beforerename", |n| n == 0).expect("改名后旧名字应搜不到");

    // —— 停止监听 ——
    stop.store(true, Ordering::Relaxed);
    let _ = watch_handle.join();

    // 线程已经 join 完，watch 线程内那份 Arc 克隆也跟着线程退出被 drop 了；
    // 这里 drop 的是最后一份引用，真正释放 IndexUpdater 持有的索引写入端句柄。
    drop(updater);

    // —— 打印实测耗时，供最终汇报 ——
    println!("\n===== M3 端到端实测耗时（预算：单文件修改到可搜索 < 3s）=====");
    println!("写入到可搜索:      {:>6} ms", t_add.as_millis());
    println!("删除到搜不到:      {:>6} ms", t_del.as_millis());
    println!("重命名-新名可搜:   {:>6} ms", t_rename_new.as_millis());
    println!("重命名-旧名消失:   {:>6} ms", t_rename_old.as_millis());
    println!("===============================================================\n");

    // 延迟预算断言只在本地验证：CI 共享跑机的抖动会让这条断言随机变红，
    // 但功能性断言（上面几个 wait_until().expect()）已经充分验证了正确性——
    // CI 负责"对不对"，性能预算留给本地"快不快"。
    if running_in_ci() {
        println!("CI=true：跳过延迟预算断言，共享跑机的抖动没法保证 3s 内完成。");
    } else {
        assert!(
            t_add <= BUDGET,
            "写入到可搜索 {}ms 超出 3s 预算",
            t_add.as_millis()
        );
        assert!(
            t_del <= BUDGET,
            "删除到搜不到 {}ms 超出 3s 预算",
            t_del.as_millis()
        );
        assert!(
            t_rename_new <= BUDGET,
            "重命名新名可搜 {}ms 超出 3s 预算",
            t_rename_new.as_millis()
        );
    }

    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(target);
    Ok(())
}

#[test]
fn watch_skips_missing_root_and_continues_watching_healthy_roots() -> Result<()> {
    common::force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let root_a = target_dir();
    let root_b = target_dir();

    std::fs::write(root_a.path().join("seed_a.md"), "healthy root a seed")?;
    std::fs::write(root_b.path().join("seed_b.md"), "vanishing root b seed")?;

    rebuild_index(index_dir.path(), root_a.path())?;
    {
        let mut updater = IndexUpdater::open(index_dir.path())?;
        dowse::add_root(index_dir.path(), root_b.path(), &mut updater)?;
    }

    let a_canonical = root_a.path().canonicalize()?;
    let b_canonical = root_b.path().canonicalize()?;
    // 模拟已注册根目录在磁盘上被删除/重命名（例如 ops-billing -> ops-tools）
    let b_path_for_delete = root_b.keep();
    dowse::remove_dir_all_retrying(&b_path_for_delete)?;
    assert!(!b_canonical.exists(), "前置条件：目录 b 应已从磁盘消失");

    // 1) 多根监听中一个根失效，不能掀翻其余健康根的实时监听
    let updater = Arc::new(Mutex::new(IndexUpdater::open(index_dir.path())?));
    let stop = Arc::new(AtomicBool::new(false));
    let roots = vec![a_canonical.clone(), b_canonical.clone()];
    let watch_handle = {
        let updater = updater.clone();
        let stop = stop.clone();
        std::thread::spawn(move || run_watch(NotifyEventSource, &roots, updater, stop, |_| {}))
    };
    std::thread::sleep(Duration::from_millis(300));

    std::fs::write(
        root_a.path().join("live_after_missing_sibling.md"),
        "健康目录继续增量更新 resilient_watch_token_991",
    )?;
    let elapsed = wait_until(index_dir.path(), "resilient_watch_token_991", |n| n == 1)
        .expect("缺失兄弟根不应中断健康根的实时监听");
    println!("缺失兄弟根容错监听耗时: {} ms", elapsed.as_millis());

    stop.store(true, Ordering::Relaxed);
    watch_handle
        .join()
        .expect("watch thread should not panic")?;

    // 2) 当全部非空根目录都不可监听时，仍应返回明确错误
    let stop_only_missing = Arc::new(AtomicBool::new(false));
    let err = run_watch(
        NotifyEventSource,
        std::slice::from_ref(&b_canonical),
        updater.clone(),
        stop_only_missing,
        |_| {},
    )
    .expect_err("全部根目录缺失时应返回错误");
    assert!(
        format!("{err:#}").contains("监听目录失败"),
        "错误链应包含监听目录失败，实际: {err:#}"
    );

    drop(updater);
    common::close_tempdir_retrying(index_dir);
    common::close_tempdir_retrying(root_a);
    Ok(())
}
