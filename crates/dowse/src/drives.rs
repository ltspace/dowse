//! 可移动盘：索引里的路径带盘符，但盘符会变、会被别的盘占用。每个根目录都记着它所在卷的
//! 标识（见 [`crate::volume::volume_id`]），动索引之前先核对，免得把"盘不在"当成
//! "文件都删了"，或者把另一个盘的文件算到这个根名下。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Result, bail};

use crate::IndexUpdater;
use crate::volume::VolumePresence;

/// 一个已收录路径现在能不能打开，不能的话是为什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathAvailability {
    /// 可以打开。
    Available,
    /// 所在的盘没有连接。
    DriveNotConnected,
    /// 这个盘符现在是另一个盘。
    DifferentDrive,
    /// 盘在，但文件或目录已被移动或删除。
    Missing,
}

/// 判断 `path` 现在能不能打开。只读元数据和卷信息，不会改动索引。
pub fn path_availability(index_dir: &Path, path: &Path) -> PathAvailability {
    let presence = match crate::meta::load_meta(index_dir) {
        Ok(meta) => meta
            .roots
            .iter()
            .find(|root| crate::meta::path_is_same_or_inside(path, root))
            .map_or_else(
                || crate::volume::volume_presence(path, None),
                |root| meta.volume_presence(root),
            ),
        Err(_) => crate::volume::volume_presence(path, None),
    };
    match presence {
        VolumePresence::Absent => PathAvailability::DriveNotConnected,
        VolumePresence::Replaced => PathAvailability::DifferentDrive,
        VolumePresence::Here if crate::cloud::path_exists_no_follow(path) => {
            PathAvailability::Available
        }
        VolumePresence::Here => PathAvailability::Missing,
    }
}

/// 同步 `root` 之前的检查。离线或者换了盘就报错，索引保持原样。
pub(crate) fn ensure_root_online(index_dir: &Path, root: &Path) -> Result<()> {
    ensure_same_drive(index_dir, root)?;
    if !crate::reconcile::is_root_accessible(root) {
        bail!(tr!(
            "索引根目录当前离线或不可访问，已跳过对账以保护存量索引: {}",
            crate::display_path(&root.to_string_lossy())
        ));
    }
    Ok(())
}

/// `root` 已注册、但它的盘符现在是另一个盘时报错。
pub(crate) fn ensure_same_drive(index_dir: &Path, root: &Path) -> Result<()> {
    let Ok(meta) = crate::meta::load_meta(index_dir) else {
        return Ok(());
    };
    let registered = meta
        .roots
        .iter()
        .find(|r| crate::meta::same_root_path(r, root));
    if registered.is_some_and(|r| meta.volume_presence(r) == VolumePresence::Replaced) {
        bail!(tr!(
            "{} 现在位于另一个盘上，已跳过以保护原来那个盘的索引。如果原来的盘已更换或重新格式化，请移除该目录后重新添加",
            crate::display_path(&root.to_string_lossy())
        ));
    }
    Ok(())
}

/// 盘不在（没连接，或者盘符被别的盘占了）的已注册根。这些根名下的变更一律不能落进索引：
/// 盘被拔掉的瞬间，系统会报告"目录被删除"。
pub(crate) fn unreachable_roots(index_dir: &Path) -> Vec<PathBuf> {
    let Ok(meta) = crate::meta::load_meta(index_dir) else {
        return Vec::new();
    };
    meta.roots
        .iter()
        .filter(|root| meta.volume_presence(root) != VolumePresence::Here)
        .cloned()
        .collect()
}

/// 一个根目录换了路径：同一个盘，现在是另一个盘符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootMove {
    /// 索引里记着的路径。
    pub from: PathBuf,
    /// 现在的路径。
    pub to: PathBuf,
}

/// `path` 在某个换了路径的根里面时，返回它的新路径。
pub(crate) fn rebase(path: &Path, moves: &[RootMove]) -> Option<PathBuf> {
    moves.iter().find_map(|m| {
        let rest = crate::meta::relative_components_inside(path, &m.from)?;
        let mut moved = m.to.clone();
        moved.extend(rest);
        Some(moved)
    })
}

/// 找出盘还在、但盘符变了的根。`roots` 是全部已注册根和它们的卷标识；给了 `only` 就只看
/// 其中这些根。拿不准的（克隆盘标识相同、新路径已被别的根占用）一律不动。
pub(crate) fn find_moves(
    roots: &[(PathBuf, Option<String>)],
    only: Option<&[PathBuf]>,
) -> Vec<RootMove> {
    let mut moves = Vec::new();
    for (root, id) in roots {
        let Some(id) = id else { continue };
        if only.is_some_and(|only| !matches_any_root(root, only))
            || crate::volume::volume_presence(root, Some(id)) == VolumePresence::Here
        {
            continue;
        }
        let mut found = crate::volume::locations_on_volume(root, id);
        found.retain(|path| crate::reconcile::is_root_accessible(path));
        if let [to] = &found[..] {
            moves.push(RootMove {
                from: root.clone(),
                to: to.clone(),
            });
        }
    }
    // 去掉一个冲突的之后，它的旧路径又会挡住别人，所以要反复检查。
    loop {
        let blocked = moves.iter().position(|m| {
            roots.iter().any(|(other, _)| {
                if *other == m.from {
                    return false;
                }
                let other = moves
                    .iter()
                    .find(|o| o.from == *other)
                    .map_or(other, |o| &o.to);
                crate::meta::path_is_same_or_inside(other, &m.to)
                    || crate::meta::path_is_same_or_inside(&m.to, other)
            })
        });
        let Some(blocked) = blocked else {
            return moves;
        };
        warn_blocked_once(&moves.remove(blocked));
    }
}

/// 监听期间每隔几秒就会再查一次，同一个冲突只提醒一回。
fn warn_blocked_once(blocked: &RootMove) {
    static WARNED: Mutex<Vec<RootMove>> = Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if warned.contains(blocked) {
        return;
    }
    warned.push(blocked.clone());
    let (from, to) = (
        crate::display_path(&blocked.from.to_string_lossy()),
        crate::display_path(&blocked.to.to_string_lossy()),
    );
    crate::diag::log_warn(
        "drives",
        tr!(
            "{from} 所在的盘现在是 {to}，但这个路径已经属于另一个已注册目录，暂不同步。请给其中一个盘换个盘符"
        ),
    );
}

/// 跟上盘符的变化：已注册目录的盘换了盘符，就把索引里的路径改过去，不重新读取文件。
/// 返回改动过的根。同步之前调用；没有变化时几乎没有开销。
pub fn follow_moved_drives(updater: &mut IndexUpdater) -> Result<Vec<RootMove>> {
    follow(updater, None)
}

/// 同 [`follow_moved_drives`]，只处理 `only` 里的根。
pub(crate) fn follow(
    updater: &mut IndexUpdater,
    only: Option<&[PathBuf]>,
) -> Result<Vec<RootMove>> {
    let index_dir = updater.index_dir().to_path_buf();
    let meta = crate::meta::load_meta(&index_dir)?;
    let roots: Vec<_> = meta
        .roots
        .iter()
        .map(|root| (root.clone(), meta.volume_of_root(root).map(str::to_string)))
        .collect();
    let moves = find_moves(&roots, only);
    if moves.is_empty() {
        return Ok(moves);
    }
    // 先改文档、后改元数据。中间崩溃的话，元数据还记着旧路径，下次启动会再走一遍这里：
    // 旧路径下已经没有文档，只剩元数据要改。
    let documents = updater.move_roots(&moves)?;
    crate::meta::move_roots(&index_dir, &moves)?;
    for m in &moves {
        crate::diag::log_info(
            "drives",
            tr!(
                "盘符已变化: {} → {}（共更新 {documents} 篇文档）",
                crate::display_path(&m.from.to_string_lossy()),
                crate::display_path(&m.to.to_string_lossy())
            ),
        );
    }
    Ok(moves)
}

/// `path` 是否在 `roots` 之一里面。
pub(crate) fn is_under_any(path: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| crate::meta::path_is_same_or_inside(path, root))
}

/// `path` 是否与 `roots` 之一指向同一个根目录（归一化 `\\?\` 前缀、分隔符与 Windows 大小写）。
pub(crate) fn matches_any_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| crate::meta::same_root_path(root, path))
}

/// 处理途中盘被拔掉：已暂存的删除不能提交。
pub(crate) fn drive_lost(root: &Path) -> anyhow::Error {
    anyhow::anyhow!(tr!(
        "处理途中磁盘断开，未改动索引: {}",
        crate::display_path(&root.to_string_lossy())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{PendingChange, PendingOp};
    use crate::volume::simulated;
    use crate::{Searcher, add_root, rebuild_index, reconcile};

    struct Fixture {
        _sandbox: tempfile::TempDir,
        index_dir: PathBuf,
        /// 模拟的盘根。
        drive: PathBuf,
        root: PathBuf,
        updater: IndexUpdater,
    }

    /// 本机一个常驻根，加上假卷 `drive` 里的 `docs`，里面有 `usb.md`。
    fn fixture(id: &str) -> Result<Fixture> {
        let sandbox = tempfile::Builder::new().prefix("dowse-drives-").tempdir()?;
        let base = sandbox.path().canonicalize()?;
        let local = base.join("local");
        std::fs::create_dir_all(&local)?;
        std::fs::write(local.join("local.md"), "localtoken")?;
        let drive = base.join("drive");
        let root = drive.join("docs");
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("usb.md"), "usbtoken")?;
        simulated::mount(&drive, Some(id));

        let index_dir = base.join("index");
        rebuild_index(&index_dir, &local)?;
        let mut updater = IndexUpdater::open(&index_dir)?;
        add_root(&index_dir, &root, &mut updater)?;
        Ok(Fixture {
            _sandbox: sandbox,
            index_dir,
            drive,
            root,
            updater,
        })
    }

    fn hits(index_dir: &Path, query: &str) -> usize {
        Searcher::open(index_dir)
            .and_then(|s| s.search(query, 10))
            .map_or(0, |hits| hits.len())
    }

    #[test]
    fn another_drive_on_the_same_letter_is_never_synced() -> Result<()> {
        let mut f = fixture("0000a001")?;
        // 换上另一个盘，同一路径下是别的文件。
        std::fs::remove_file(f.root.join("usb.md"))?;
        std::fs::write(f.root.join("other.md"), "othertoken")?;
        simulated::mount(&f.drive, Some("0000a002"));

        assert!(reconcile(&f.root, &mut f.updater).is_err());
        assert!(crate::rebuild_root(&f.index_dir, &f.root, &mut f.updater).is_err());
        f.updater.apply(&[
            PendingChange {
                path: f.root.join("other.md"),
                op: PendingOp::Upsert,
            },
            PendingChange {
                path: f.root.join("usb.md"),
                op: PendingOp::Remove,
            },
        ])?;
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);
        assert_eq!(hits(&f.index_dir, "othertoken"), 0);
        assert_eq!(
            path_availability(&f.index_dir, &f.root.join("usb.md")),
            PathAvailability::DifferentDrive
        );

        // 原来的盘回来，照常同步。
        std::fs::remove_file(f.root.join("other.md"))?;
        std::fs::write(f.root.join("usb.md"), "usbtoken")?;
        std::fs::write(f.root.join("new.md"), "newtoken")?;
        simulated::mount(&f.drive, Some("0000a001"));
        assert_eq!(reconcile(&f.root, &mut f.updater)?.added, 1);
        assert_eq!(hits(&f.index_dir, "newtoken"), 1);
        Ok(())
    }

    #[test]
    fn unplugging_a_drive_does_not_empty_its_index() -> Result<()> {
        let mut f = fixture("0000a011")?;
        simulated::mount(&f.drive, None);
        // 拔盘时监听会报告整个根目录被删除。
        f.updater.apply(&[PendingChange {
            path: f.root.clone(),
            op: PendingOp::RemoveTree,
        }])?;
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);
        assert_eq!(
            path_availability(&f.index_dir, &f.root.join("usb.md")),
            PathAvailability::DriveNotConnected
        );

        // 很快又插回来：事件处理时目录已经在了，同样不能删（包括不带 `\\?\` 前缀的监听路径）。
        simulated::mount(&f.drive, Some("0000a011"));
        let display_root = PathBuf::from(crate::display_path(&f.root.to_string_lossy()));
        f.updater.apply(&[PendingChange {
            path: f.root.clone(),
            op: PendingOp::RemoveTree,
        }])?;
        f.updater.apply(&[PendingChange {
            path: display_root,
            op: PendingOp::RemoveTree,
        }])?;
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);

        // 盘在、文件真的删了，才从索引里删。
        std::fs::remove_file(f.root.join("usb.md"))?;
        assert_eq!(
            path_availability(&f.index_dir, &f.root.join("usb.md")),
            PathAvailability::Missing
        );
        f.updater.apply(&[PendingChange {
            path: f.root.join("usb.md"),
            op: PendingOp::Remove,
        }])?;
        assert_eq!(hits(&f.index_dir, "usbtoken"), 0);

        // 离线的根仍然可以移除。
        simulated::mount(&f.drive, None);
        crate::remove_root(&f.index_dir, &f.root, &mut f.updater)?;
        assert!(crate::meta::load_meta(&f.index_dir)?.root_volumes.len() <= 1);
        Ok(())
    }

    #[test]
    fn older_indexes_learn_the_drive_on_the_next_sync() -> Result<()> {
        let mut f = fixture("0000a021")?;
        let mut meta = crate::meta::load_meta(&f.index_dir)?;
        meta.root_volumes.clear();
        crate::meta::save_meta(&f.index_dir, &meta)?;

        reconcile(&f.root, &mut f.updater)?;
        let meta = crate::meta::load_meta(&f.index_dir)?;
        assert_eq!(meta.volume_of_root(&f.root), Some("0000a021"));
        Ok(())
    }

    /// 把 `f` 的盘挪到 `to`，相当于换了盘符。
    fn replug(f: &Fixture, id: &str, to: &str) -> Result<PathBuf> {
        let drive = f.drive.with_file_name(to);
        std::fs::rename(&f.drive, &drive)?;
        simulated::mount(&f.drive, None);
        simulated::mount(&drive, Some(id));
        Ok(drive)
    }

    #[test]
    fn a_new_drive_letter_is_followed_without_reading_files() -> Result<()> {
        let mut f = fixture("0000b001")?;
        // 长正文、短正文、已识别的图片、独立策略，都要跟过去。
        let long = format!("longtoken {}", "长正文 ".repeat(200));
        std::fs::create_dir_all(f.root.join("sub"))?;
        std::fs::write(f.root.join("sub").join("Long.md"), &long)?;
        reconcile(&f.root, &mut f.updater)?;
        let opts = crate::RootOptions {
            ocr_enabled: Some(false),
            ..Default::default()
        };
        crate::set_root_options(&f.index_dir, &f.root, opts)?;
        let queue = crate::OcrQueue::for_index_dir(&f.index_dir);
        queue.mark_processed(f.root.join("scan.png"), 1, 2, "recognized".into());
        queue.enqueue(f.root.join("todo.png"), 3, 4);
        queue.enqueue(f.root.join("busy.png"), 5, 6);
        assert!(queue.pop_pending().is_some(), "一张正在识别");

        let new_root = replug(&f, "0000b001", "drive-f")?.join("docs");
        // 内容换掉、时间不同：只要没去读文件，搜到的仍是旧内容。
        std::fs::write(new_root.join("usb.md"), "changedtoken")?;
        let moves = follow_moved_drives(&mut f.updater)?;
        assert_eq!(
            moves,
            vec![RootMove {
                from: f.root.clone(),
                to: new_root.clone(),
            }]
        );
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);
        assert_eq!(hits(&f.index_dir, "changedtoken"), 0);

        let searcher = Searcher::open(&f.index_dir)?;
        let long_path = new_root.join("sub").join("Long.md");
        for query in ["longtoken", "Long", "path:drive-f longtoken"] {
            let found = searcher.search(query, 10)?;
            assert_eq!(found.len(), 1, "{query}");
            assert_eq!(Path::new(&found[0].path), long_path);
        }
        assert_eq!(hits(&f.index_dir, "localtoken"), 1, "其它根不受影响");

        let meta = crate::meta::load_meta(&f.index_dir)?;
        assert!(meta.roots.contains(&new_root) && !meta.roots.contains(&f.root));
        assert_eq!(meta.options_for_root(&new_root), opts);
        // 改过策略还没对账的标记也要跟过去。
        assert_eq!(meta.resync_roots, std::slice::from_ref(&new_root));
        assert_eq!(meta.volume_of_root(&new_root), Some("0000b001"));
        assert_eq!(meta.volume_of_root(&f.root), None);
        assert_eq!(
            queue.cached_content(&new_root.join("scan.png"), 1, 2),
            Some("recognized".into())
        );
        assert!(queue.is_pending(&new_root.join("todo.png"), 3, 4));
        assert!(queue.is_pending(&new_root.join("busy.png"), 5, 6));

        // 之后照常同步，只处理真正变了的那个文件。
        let stats = reconcile(&new_root, &mut f.updater)?;
        assert_eq!((stats.added, stats.modified, stats.removed), (0, 1, 0));
        assert_eq!(hits(&f.index_dir, "changedtoken"), 1);
        assert!(follow_moved_drives(&mut f.updater)?.is_empty());
        Ok(())
    }

    #[test]
    fn a_crash_between_index_and_metadata_is_repaired() -> Result<()> {
        let mut f = fixture("0000b011")?;
        let new_root = replug(&f, "0000b011", "drive-f")?.join("docs");
        f.updater.move_roots(&[RootMove {
            from: f.root.clone(),
            to: new_root.clone(),
        }])?;
        // 元数据没来得及改就崩溃了。
        assert_eq!(follow_moved_drives(&mut f.updater)?.len(), 1);
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);
        assert_eq!(reconcile(&new_root, &mut f.updater)?, Default::default());
        Ok(())
    }

    #[test]
    fn two_drives_can_swap_letters() -> Result<()> {
        let mut f = fixture("0000b021")?;
        let other = f.drive.with_file_name("drive-g");
        std::fs::create_dir_all(other.join("docs"))?;
        std::fs::write(other.join("docs").join("usb.md"), "gtoken")?;
        simulated::mount(&other, Some("0000b022"));
        add_root(&f.index_dir, &other.join("docs"), &mut f.updater)?;

        let parked = f.drive.with_file_name("parked");
        std::fs::rename(&f.drive, &parked)?;
        std::fs::rename(&other, &f.drive)?;
        std::fs::rename(&parked, &other)?;
        simulated::mount(&f.drive, Some("0000b022"));
        simulated::mount(&other, Some("0000b021"));

        assert_eq!(follow_moved_drives(&mut f.updater)?.len(), 2);
        let searcher = Searcher::open(&f.index_dir)?;
        for (token, drive) in [("usbtoken", &other), ("gtoken", &f.drive)] {
            let found = searcher.search(token, 10)?;
            assert_eq!(found.len(), 1);
            assert_eq!(Path::new(&found[0].path), drive.join("docs").join("usb.md"));
        }
        for drive in [&f.drive, &other] {
            assert_eq!(
                reconcile(&drive.join("docs"), &mut f.updater)?,
                Default::default()
            );
        }
        Ok(())
    }

    #[test]
    fn a_letter_already_used_by_another_folder_is_left_alone() -> Result<()> {
        let mut f = fixture("0000b031")?;
        let other = f.drive.with_file_name("drive-g");
        std::fs::create_dir_all(other.join("docs"))?;
        std::fs::write(other.join("docs").join("g.md"), "gtoken")?;
        simulated::mount(&other, Some("0000b032"));
        add_root(&f.index_dir, &other.join("docs"), &mut f.updater)?;

        // 第二个盘拔掉，第一个盘插回来正好拿到它的盘符。
        simulated::mount(&f.drive, None);
        simulated::mount(&other, Some("0000b031"));
        assert!(follow_moved_drives(&mut f.updater)?.is_empty());
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);
        assert_eq!(hits(&f.index_dir, "gtoken"), 1);
        Ok(())
    }

    #[test]
    fn full_rebuild_follows_a_new_drive_letter() -> Result<()> {
        let f = fixture("0000b041")?;
        let new_root = replug(&f, "0000b041", "drive-f")?.join("docs");
        drop(f.updater);
        let result = crate::rebuild_all_roots_with_progress(&f.index_dir, None, |_| {})?;
        assert!(result.offline_roots.is_empty());
        assert!(result.rebuilt_roots.contains(&new_root));
        assert_eq!(hits(&f.index_dir, "usbtoken"), 1);
        Ok(())
    }

    /// 监听期间拔盘、插回、换盘符。
    #[test]
    fn a_running_watcher_resumes_when_the_drive_comes_back() -> Result<()> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        let f = fixture("0000c001")?;
        let index_dir = f.index_dir.clone();
        let wait = |query: &str, expected: usize| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while hits(&index_dir, query) != expected {
                assert!(Instant::now() < deadline, "{query}: 应有 {expected} 条");
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        let moves = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = {
            let updater = Arc::new(Mutex::new(f.updater));
            // 监听路径不带 `\\?\` 前缀，跟注册的写法不同。
            let roots: Vec<PathBuf> = crate::registered_roots(&index_dir)?
                .iter()
                .map(|root| crate::display_path(&root.to_string_lossy()).into())
                .collect();
            let (moves, stop) = (moves.clone(), stop.clone());
            std::thread::spawn(move || {
                crate::NotifyEventSource::run_with_probe_interval(
                    &roots,
                    updater,
                    stop,
                    Duration::from_millis(50),
                    move |progress| {
                        if let crate::WatchProgress::RootMoved(m) = progress {
                            moves.lock().unwrap().push(m);
                        }
                    },
                )
            })
        };
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(f.root.join("live.md"), "livetoken")?;
        wait("livetoken", 1);

        // 拔掉。假卷的目录其实还在，所以要确认监听真的摘掉了。
        simulated::mount(&f.drive, None);
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(f.root.join("away.md"), "awaytoken")?;
        std::fs::remove_file(f.root.join("live.md"))?;
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(hits(&index_dir, "awaytoken"), 0);
        assert_eq!(hits(&index_dir, "livetoken"), 1);

        // 同一个盘符插回来：先补账，再继续实时监听。
        simulated::mount(&f.drive, Some("0000c001"));
        wait("awaytoken", 1);
        wait("livetoken", 0);
        std::fs::write(f.root.join("again.md"), "againtoken")?;
        wait("againtoken", 1);

        // 换个盘符插回来。监听着的目录可以改名，等它摘掉再说。
        simulated::mount(&f.drive, None);
        std::thread::sleep(Duration::from_millis(300));
        let drive = f.drive.with_file_name("drive-f");
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Err(err) = std::fs::rename(&f.drive, &drive) {
            assert!(Instant::now() < deadline, "监听应已放开目录: {err}");
            std::thread::sleep(Duration::from_millis(50));
        }
        simulated::mount(&drive, Some("0000c001"));
        let deadline = Instant::now() + Duration::from_secs(20);
        while moves.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "应跟上新盘符");
            std::thread::sleep(Duration::from_millis(30));
        }
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(drive.join("docs").join("moved.md"), "movedtoken")?;
        wait("movedtoken", 1);
        let found = Searcher::open(&index_dir)?.search("usbtoken", 10)?;
        assert_eq!(found.len(), 1);
        assert_eq!(Path::new(&found[0].path), drive.join("docs").join("usb.md"));

        stop.store(true, Ordering::Relaxed);
        watcher.join().expect("监听线程不应 panic")?;
        Ok(())
    }

    /// 根目录被删后又重建（或者拔掉后很快插回）：notify 已经停掉那个监听，要重新挂上。
    #[test]
    fn a_dead_watch_is_attached_again() -> Result<()> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        let f = fixture("0000c011")?;
        let index_dir = f.index_dir.clone();
        let roots = crate::registered_roots(&index_dir)?;
        let updater = Arc::new(Mutex::new(f.updater));
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                crate::NotifyEventSource::run_with_probe_interval(
                    &roots,
                    updater,
                    stop,
                    Duration::from_millis(50),
                    |_| {},
                )
            })
        };
        std::thread::sleep(Duration::from_millis(200));
        crate::remove_dir_all_retrying(&f.root)?;
        std::thread::sleep(Duration::from_millis(800));
        std::fs::create_dir_all(&f.root)?;
        std::thread::sleep(Duration::from_millis(500));
        std::fs::write(f.root.join("back.md"), "backtoken")?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while hits(&index_dir, "backtoken") != 1 {
            assert!(Instant::now() < deadline, "重建的目录应重新被监听");
            std::thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(hits(&index_dir, "usbtoken"), 0, "盘在，文件确实删了");
        stop.store(true, Ordering::Relaxed);
        watcher.join().expect("监听线程不应 panic")?;
        Ok(())
    }

    #[test]
    fn full_rebuild_keeps_the_identity_of_replaced_drives() -> Result<()> {
        let f = fixture("0000a031")?;
        drop(f.updater);
        simulated::mount(&f.drive, Some("0000a032"));
        let result = crate::rebuild_all_roots_with_progress(&f.index_dir, None, |_| {})?;
        assert_eq!(result.offline_roots, vec![f.root.clone()]);
        let meta = crate::meta::load_meta(&f.index_dir)?;
        assert_eq!(meta.volume_of_root(&f.root), Some("0000a031"));
        Ok(())
    }
}
