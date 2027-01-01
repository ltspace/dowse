//! 用真实的虚拟磁盘验证可移动盘：监听期间拔盘、换盘符插回、盘符被别的盘占用。
//!
//! 要管理员权限，还会临时挂载虚拟磁盘，所以默认不跑。在管理员终端里执行：
//!
//! ```text
//! cargo test -p dowse --test removable_drive -- --ignored --nocapture --test-threads=1
//! ```
//!
//! 只操作自己在临时目录里新建的 `.vhdx` 文件和空闲盘符，结束（包括失败）时卸载并删除。
//! 不需要特殊权限的同类用例见 `src/drives.rs`。

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use dowse::{
    IndexUpdater, PathAvailability, Searcher, WatchProgress, add_root, path_availability,
    rebuild_index, reconcile, watch_roots_auto,
};

mod common;

/// 监听每 15 秒检查一次盘的状态，留足余量。
const TIMEOUT: Duration = Duration::from_secs(90);

fn diskpart(dir: &Path, script: &str) -> Result<()> {
    let file = dir.join("diskpart.txt");
    std::fs::write(&file, script)?;
    let out = Command::new("diskpart").arg("/s").arg(&file).output()?;
    ensure!(
        out.status.success(),
        "diskpart 失败（需要管理员权限）:\n{script}\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(())
}

/// 从后往前找两个没被占用的盘符。空读卡器也占着盘符，报的是"未就绪"而不是"找不到路径"。
fn free_letters() -> Result<[char; 2]> {
    const ERROR_PATH_NOT_FOUND: i32 = 3;
    let mut free = ('H'..='Z').rev().filter(|letter| {
        std::fs::metadata(format!(r"{letter}:\"))
            .is_err_and(|err| err.raw_os_error() == Some(ERROR_PATH_NOT_FOUND))
    });
    let mut next = || free.next().context("没有空闲盘符");
    Ok([next()?, next()?])
}

struct Disk {
    dir: PathBuf,
    file: PathBuf,
}

impl Disk {
    fn create(dir: &Path, name: &str, fs: &str, letter: char) -> Result<Self> {
        let disk = Disk {
            dir: dir.to_path_buf(),
            file: dir.join(format!("{name}.vhdx")),
        };
        diskpart(
            dir,
            &format!(
                "create vdisk file=\"{0}\" maximum=128 type=expandable\n\
                 select vdisk file=\"{0}\"\nattach vdisk\ncreate partition primary\n\
                 format fs={fs} quick\nassign letter={letter}\n",
                disk.file.display()
            ),
        )?;
        Ok(disk)
    }

    fn unplug(&self) -> Result<()> {
        diskpart(
            &self.dir,
            &format!(
                "select vdisk file=\"{}\"\ndetach vdisk\n",
                self.file.display()
            ),
        )
    }

    fn plug(&self, letter: char) -> Result<()> {
        // 系统可能先分配原来的盘符，`assign` 会直接改掉。
        diskpart(
            &self.dir,
            &format!(
                "select vdisk file=\"{}\"\nattach vdisk\nselect partition 1\nassign letter={letter}\n",
                self.file.display()
            ),
        )
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = self.unplug();
        let _ = std::fs::remove_file(&self.file);
    }
}

fn hits(index_dir: &Path, query: &str) -> usize {
    Searcher::open(index_dir)
        .and_then(|s| s.search(query, 10))
        .map_or(0, |hits| hits.len())
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < TIMEOUT, "超时: {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("{what}: {:.1}s", start.elapsed().as_secs_f32());
}

fn scenario(fs: &str) -> Result<()> {
    let sandbox = tempfile::Builder::new().prefix("dowse-vhd-").tempdir()?;
    let base = sandbox.path().canonicalize()?;
    let plain = PathBuf::from(dowse::display_path(&base.to_string_lossy()));
    let local = base.join("local");
    std::fs::create_dir_all(&local)?;
    std::fs::write(local.join("local.md"), "localtoken")?;
    let index_dir = base.join("index");
    rebuild_index(&index_dir, &local)?;

    let [first, second] = free_letters()?;
    let docs = |letter: char| PathBuf::from(format!(r"\\?\{letter}:\docs"));
    let usb = Disk::create(&plain, "usb", fs, first)?;
    std::fs::create_dir_all(docs(first))?;
    std::fs::write(docs(first).join("usb.md"), "usbtoken")?;

    let mut updater = IndexUpdater::open(&index_dir)?;
    add_root(&index_dir, &docs(first), &mut updater)?;
    assert_eq!(hits(&index_dir, "usbtoken"), 1);

    let updater = Arc::new(Mutex::new(updater));
    let stop = Arc::new(AtomicBool::new(false));
    let moves = Arc::new(Mutex::new(Vec::new()));
    let watcher = {
        let roots = dowse::registered_roots(&index_dir)?;
        let (index_dir, updater) = (index_dir.clone(), updater.clone());
        let (stop, moves) = (stop.clone(), moves.clone());
        std::thread::spawn(move || {
            watch_roots_auto(&index_dir, &roots, updater, stop, move |progress| {
                if let WatchProgress::RootMoved(m) = progress {
                    moves.lock().unwrap().push(m);
                }
            })
        })
    };
    // 监听挂上之前写的文件由启动对账收录，两种情况都算数。
    std::thread::sleep(Duration::from_secs(3));
    std::fs::write(docs(first).join("live.md"), "livetoken")?;
    wait_for("实时监听", || hits(&index_dir, "livetoken") == 1);

    usb.unplug()?;
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(hits(&index_dir, "usbtoken"), 1, "拔盘不能清空索引");
    assert_eq!(
        path_availability(&index_dir, &docs(first).join("usb.md")),
        PathAvailability::DriveNotConnected
    );

    usb.plug(second)?;
    wait_for("跟上新盘符", || !moves.lock().unwrap().is_empty());
    let found = Searcher::open(&index_dir)?.search("usbtoken", 10)?;
    assert_eq!(found.len(), 1);
    assert_eq!(Path::new(&found[0].path), docs(second).join("usb.md"));
    assert_eq!(
        path_availability(&index_dir, &docs(second).join("usb.md")),
        PathAvailability::Available
    );
    std::fs::write(docs(second).join("after.md"), "aftertoken")?;
    wait_for("换盘符后继续监听", || {
        hits(&index_dir, "aftertoken") == 1
    });

    stop.store(true, Ordering::Relaxed);
    watcher.join().expect("监听线程不应 panic")?;

    // 拔掉，另一个盘占用它的盘符。
    usb.unplug()?;
    let other = Disk::create(&plain, "other", fs, second)?;
    std::fs::create_dir_all(docs(second))?;
    std::fs::write(docs(second).join("other.md"), "othertoken")?;
    {
        let mut updater = updater.lock().unwrap();
        assert!(reconcile(&docs(second), &mut updater).is_err());
    }
    assert_eq!(hits(&index_dir, "usbtoken"), 1);
    assert_eq!(hits(&index_dir, "othertoken"), 0);
    assert_eq!(
        path_availability(&index_dir, &docs(second).join("usb.md")),
        PathAvailability::DifferentDrive
    );

    drop((other, usb, updater));
    common::close_tempdir_retrying(sandbox);
    Ok(())
}

#[test]
#[ignore = "需要管理员权限，会临时挂载虚拟磁盘"]
fn exfat_drive_can_be_unplugged_and_change_letter() -> Result<()> {
    scenario("exfat")
}

/// 管理员身份 + NTFS 走 USN 快速路径，拔盘后要能退回普通监听并继续等盘回来。
#[test]
#[ignore = "需要管理员权限，会临时挂载虚拟磁盘"]
fn ntfs_drive_can_be_unplugged_and_change_letter() -> Result<()> {
    scenario("ntfs")
}
