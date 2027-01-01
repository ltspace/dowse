//! 可移动盘：索引里的路径带盘符，但盘符会变、会被别的盘占用。每个根目录都记着它所在卷的
//! 标识（见 [`crate::volume::volume_id`]），动索引之前先核对，免得把"盘不在"当成
//! "文件都删了"，或者把另一个盘的文件算到这个根名下。

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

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
    use crate::{IndexUpdater, Searcher, add_root, rebuild_index, reconcile};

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
