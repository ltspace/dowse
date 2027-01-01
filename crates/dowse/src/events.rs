//! 文件系统事件的归一类型（[`WatchEvent`]）和防抖合并队列（[`Debouncer`]）。
//! 事件源（notify 或 USN Journal）产出 `WatchEvent`，`Debouncer` 在静默窗口
//! 内把同一路径的多次事件合并成一条最终意图（[`PendingChange`]），供
//! `IndexUpdater` 批量落进索引。纯内存逻辑，不碰时钟也不碰磁盘。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 静默窗口（毫秒）：编辑器保存一次会连发写临时文件/改名/改属性等好几个事件，
/// 编译或下载一秒能产出几百个。攒够这段时间没有新事件，再把这一批一起处理。
/// 这个常量给宿主的事件循环设 recv 超时用——防抖队列本身不碰时钟，方便纯逻辑测试。
pub(crate) const QUIET_WINDOW_MS: u64 = 500;

/// 水位阈值：待处理的 path 攒到这么多就立刻刷一批，不再等静默窗口，防内存膨胀。
pub(crate) const WATER_LEVEL: usize = 5000;

/// 文件系统监听的原始事件。事件源（notify，或将来里程碑 6 的 USN Journal）
/// 把各平台的原生事件归一成这几类再喂进防抖队列。刻意只带路径、不带时间戳/inode
/// 等平台细节，让防抖/合并逻辑是纯函数，不依赖真实文件系统。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// 文件新建或修改。两者索引操作相同（先删后加，天然幂等），归成一类。
    Upsert(PathBuf),
    /// 目录整体新建或移入监听范围：只是个标记，不带展开后的文件列表。
    /// 真正"这个目录底下有哪些文件"的完整 walk 挪到消费侧线程做（见
    /// `watch.rs::emit_upsert` 的说明）——产出这个事件的一方（notify 回调
    /// 线程）绝不能自己做这个耗时的 walk，否则会挡住它继续收新事件。
    UpsertDir(PathBuf),
    /// 单个文件删除。
    Remove(PathBuf),
    /// 目录删除、或改名移出监听范围：整棵子树要从索引里前缀圈选删除。
    RemoveDir(PathBuf),
    /// 重命名，from/to 都由事件源给出。防抖队列按"删旧名 + 加新名"拆开处理；
    /// 只有一边落在监听根内时（移入/移出），就退化成单边的加/删。
    Rename {
        /// 重命名前的原路径，对应"删旧名"。
        from: PathBuf,
        /// 重命名后的新路径，对应"加新名"。
        to: PathBuf,
    },
}

/// 一个 path 在防抖窗口内合并后的最终意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingOp {
    /// 先删后加。新建、修改、重命名的新名都落到这里。
    Upsert,
    /// 目录整体新建/移入：展开成其下每个文件各自 upsert，在消费侧线程
    /// （`IndexUpdater::apply`）里做实际的 walk，跟 `RemoveTree` 是同一套
    /// "前缀圈选"思路的镜像——只不过一个是删、一个是加。
    UpsertTree,
    /// 删除单个文件的索引文档。
    Remove,
    /// 前缀圈选删除整棵子树。
    RemoveTree,
    /// 同一路径在防抖窗口内“先删目录子树、后建同名普通文件”：先按前缀圈选删除旧目录子树（含旧子树 OCR 队列），
    /// 再对新的同名普通文件执行先删后加，防止旧目录下的子文件残留在索引里变成幽灵记录。
    ReplaceTreeWithFile,
}

/// 防抖合并后交给更新器的一条变更。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChange {
    /// 发生变更的路径。对目录类操作（`UpsertTree`/`RemoveTree`）是子树的根。
    pub path: PathBuf,
    /// 这个路径合并后的最终意图。
    pub op: PendingOp,
}

/// 防抖队列：500ms 静默窗口内合并同一 path 的多次事件，只保留最终状态；
/// 水位到 WATER_LEVEL 就提示宿主强制刷批。纯内存逻辑，不碰时钟也不碰磁盘——
/// 时间窗口由宿主的事件循环（watch.rs）用 recv 超时驱动。
pub struct Debouncer {
    /// 监听根列表，用来判定 rename 的某一端是否落在监听范围内。
    roots: Vec<PathBuf>,
    /// 索引自己的文件，见 [`Self::ignoring_storage_of`]。
    own_storage: Option<crate::storage::StorageFilter>,
    /// 规范化路径键（`meta::normalize_path_key`，Windows 下大小写折叠且剥除 `\\?\`） -> (最新原始路径, 最终意图)。
    /// 用 BTreeMap 保证单次合并/退回恒为 O(log N)（满水位 5000 文件风暴毫秒级完成，杜绝线性扫描退化为 O(N²)），
    /// 同时让 drain 出来的批次顺序确定，方便测试和复现。
    pending: BTreeMap<String, (PathBuf, PendingOp)>,
}

impl Debouncer {
    /// 新建一个防抖队列。`roots` 是监听根列表，用来判定 rename 的某一端是否
    /// 落在监听范围内；传空列表表示不做范围过滤（视为所有路径都在范围内）。
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            own_storage: None,
            pending: BTreeMap::new(),
        }
    }

    /// 忽略索引自己的文件。索引放在被监听的盘上时，每次提交都会改动这些文件；不忽略的话，
    /// 提交引发事件、事件又引发提交，永远停不下来。
    pub(crate) fn ignoring_storage_of(mut self, index_dir: &Path) -> Self {
        self.own_storage = Some(crate::storage::StorageFilter::new(index_dir));
        self
    }

    /// 事件是否只涉及索引自己的文件。
    pub(crate) fn is_own_change(&self, event: &WatchEvent) -> bool {
        let Some(storage) = &self.own_storage else {
            return false;
        };
        match event {
            WatchEvent::Upsert(p) | WatchEvent::Remove(p) | WatchEvent::RemoveDir(p) => {
                storage.is_own_file(p)
            }
            WatchEvent::UpsertDir(p) => storage.is_own_file(p) || storage.is_storage_dir(p),
            WatchEvent::Rename { from, to } => storage.is_own_file(from) && storage.is_own_file(to),
        }
    }

    /// 某个监听根换了路径。
    pub(crate) fn root_moved(&mut self, moved: &crate::drives::RootMove) {
        for root in &mut self.roots {
            if crate::meta::same_root_path(root, &moved.from) {
                root.clone_from(&moved.to);
            }
        }
    }

    /// 判定路径是否落在任一监听根内。根列表为空时不做过滤（视为都在范围内），
    /// 避免退化成"什么都不处理"。统一复用 `meta::path_is_same_or_inside` 兼容
    /// Windows 大小写差异与 `\\?\` 扩展长度前缀，且严守目录组件边界（`/watch` 不误配 `/watchother`）。
    fn in_scope(&self, path: &Path) -> bool {
        self.roots.is_empty()
            || self
                .roots
                .iter()
                .any(|r| crate::meta::path_is_same_or_inside(path, r))
    }

    fn insert_file_upsert(&mut self, path: PathBuf) {
        let key = crate::meta::normalize_path_key(&path);
        let next_op = match self.pending.remove(&key).map(|(_, op)| op) {
            Some(
                PendingOp::RemoveTree | PendingOp::ReplaceTreeWithFile | PendingOp::UpsertTree,
            ) => PendingOp::ReplaceTreeWithFile,
            _ => PendingOp::Upsert,
        };
        self.pending.insert(key, (path, next_op));
    }

    fn insert_file_remove(&mut self, path: PathBuf) {
        let key = crate::meta::normalize_path_key(&path);
        let next_op = match self.pending.remove(&key).map(|(_, op)| op) {
            Some(PendingOp::RemoveTree | PendingOp::ReplaceTreeWithFile) => PendingOp::RemoveTree,
            _ => PendingOp::Remove,
        };
        self.pending.insert(key, (path, next_op));
    }

    fn prune_descendants_by_key(&mut self, dir_key: &str) {
        if dir_key.is_empty() {
            return;
        }
        let sep = if dir_key.starts_with('/') { '/' } else { '\\' };
        let prefix = if dir_key.ends_with(['\\', '/']) {
            dir_key.to_string()
        } else {
            format!("{dir_key}{sep}")
        };
        let to_remove: Vec<String> = self
            .pending
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .map(|(k, _)| k.clone())
            .collect();
        for k in to_remove {
            self.pending.remove(&k);
        }
    }

    /// 吃进一个事件，合并进队列。返回 true 表示水位到了、宿主应立即刷一批。
    pub fn push(&mut self, event: WatchEvent) -> bool {
        if self.is_own_change(&event) {
            return false;
        }
        match event {
            WatchEvent::Upsert(p) => {
                self.insert_file_upsert(p);
            }
            WatchEvent::UpsertDir(p) => {
                let key = crate::meta::normalize_path_key(&p);
                self.pending.insert(key, (p, PendingOp::UpsertTree));
            }
            WatchEvent::Remove(p) => {
                self.insert_file_remove(p);
            }
            WatchEvent::RemoveDir(p) => {
                // 整棵目录删除按有序前缀区间 O(log N + K) 清理窗口内早先到达的子路径事件。
                let key = crate::meta::normalize_path_key(&p);
                self.prune_descendants_by_key(&key);
                self.pending.insert(key, (p, PendingOp::RemoveTree));
            }
            WatchEvent::Rename { from, to } => {
                // 删旧名 + 加新名；某一端不在监听范围内就只处理另一端。
                if self.in_scope(&from) {
                    self.insert_file_remove(from);
                }
                if self.in_scope(&to) {
                    self.insert_file_upsert(to);
                }
            }
        }
        self.pending.len() >= WATER_LEVEL
    }

    /// 队列里当前是否没有待处理的变更。
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// 队列里当前待处理（合并后）的变更条数。
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// 取走当前所有待处理变更并清空队列。按规范化路径键排序返回，顺序确定。
    pub fn drain(&mut self) -> Vec<PendingChange> {
        std::mem::take(&mut self.pending)
            .into_values()
            .map(|(path, op)| PendingChange { path, op })
            .collect()
    }

    /// 提交失败时把一批变更退回队列、下个窗口重试。
    /// 若同一 path 在退回期间已经来了更新的事件，新事件（更晚的状态）优先，不被这批旧的覆盖；
    /// 若退回的旧操作包含目录子树清理语义（`RemoveTree` / `ReplaceTreeWithFile`），
    /// 而新事件是同名普通文件 `Upsert` / `Remove`，则自动升级为 `ReplaceTreeWithFile` / `RemoveTree`
    /// 以免丢失旧目录子树清理。
    pub fn requeue(&mut self, changes: Vec<PendingChange>) {
        for change in changes {
            let key = crate::meta::normalize_path_key(&change.path);
            if let Some((_, newer_op)) = self.pending.get_mut(&key) {
                if matches!(
                    change.op,
                    PendingOp::RemoveTree | PendingOp::ReplaceTreeWithFile
                ) {
                    match *newer_op {
                        PendingOp::Upsert => *newer_op = PendingOp::ReplaceTreeWithFile,
                        PendingOp::Remove => *newer_op = PendingOp::RemoveTree,
                        _ => {}
                    }
                }
            } else {
                self.pending.insert(key, (change.path, change.op));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        // 用不依赖真实文件系统的绝对路径，纯逻辑测试。
        if cfg!(windows) {
            PathBuf::from(r"C:\watch")
        } else {
            PathBuf::from("/watch")
        }
    }

    fn under(root: &Path, rel: &str) -> PathBuf {
        root.join(rel)
    }

    #[test]
    fn multiple_events_on_same_path_merge_into_one() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let p = under(&r, "a.md");

        d.push(WatchEvent::Upsert(p.clone()));
        d.push(WatchEvent::Upsert(p.clone()));
        d.push(WatchEvent::Remove(p.clone()));
        d.push(WatchEvent::Upsert(p.clone()));

        let batch = d.drain();
        assert_eq!(
            batch,
            vec![PendingChange {
                path: p,
                op: PendingOp::Upsert,
            }],
            "同一 path 的多次事件应合并成一条，保留最后状态"
        );
        assert!(d.is_empty(), "drain 之后队列应清空");
    }

    #[test]
    fn changes_to_the_index_itself_are_ignored() {
        let data = under(&root(), "data");
        let index = data.join("index");
        let mut d = Debouncer::new(vec![root()]).ignoring_storage_of(&index);
        d.push(WatchEvent::UpsertDir(data.clone()));
        d.push(WatchEvent::UpsertDir(index.join("generations")));
        d.push(WatchEvent::Upsert(index.join("meta.json")));
        d.push(WatchEvent::Upsert(data.join("index-ocr-inflight.json")));
        d.push(WatchEvent::RemoveDir(data.join("index-ocr-inflight.json")));
        d.push(WatchEvent::Rename {
            from: index.join(".tmp1"),
            to: index.join(".managed.json"),
        });
        assert!(d.is_empty(), "{:?}", d.drain());

        // 旁边的普通文件照常处理。
        d.push(WatchEvent::Upsert(data.join("notes.md")));
        d.push(WatchEvent::UpsertDir(under(&root(), "data2")));
        d.push(WatchEvent::Rename {
            from: index.join("x"),
            to: under(&root(), "x.md"),
        });
        assert!(d.len() >= 3);
    }

    #[test]
    fn create_then_delete_ends_as_remove() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let p = under(&r, "tmp.md");
        d.push(WatchEvent::Upsert(p.clone()));
        d.push(WatchEvent::Remove(p.clone()));
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: p,
                op: PendingOp::Remove
            }]
        );
    }

    #[test]
    fn rename_both_sides_in_scope_becomes_remove_old_upsert_new() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let from = under(&r, "old.md");
        let to = under(&r, "new.md");

        d.push(WatchEvent::Rename {
            from: from.clone(),
            to: to.clone(),
        });

        let batch = d.drain();
        assert_eq!(batch.len(), 2, "双边都在监听内：删旧 + 加新，共两条");
        assert!(batch.contains(&PendingChange {
            path: from,
            op: PendingOp::Remove
        }));
        assert!(batch.contains(&PendingChange {
            path: to,
            op: PendingOp::Upsert
        }));
    }

    #[test]
    fn rename_only_target_in_scope_becomes_upsert() {
        // 文件从监听范围外移进来：只有新名在范围内，当"新增"处理。
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let outside = if cfg!(windows) {
            PathBuf::from(r"C:\elsewhere\old.md")
        } else {
            PathBuf::from("/elsewhere/old.md")
        };
        let to = under(&r, "moved-in.md");

        d.push(WatchEvent::Rename {
            from: outside,
            to: to.clone(),
        });

        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: to,
                op: PendingOp::Upsert
            }],
            "只有新名在监听内，应只产生一条 Upsert"
        );
    }

    #[test]
    fn rename_only_source_in_scope_becomes_remove() {
        // 文件被移出监听范围：只有旧名在范围内，当"删除"处理。
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let from = under(&r, "moved-out.md");
        let outside = if cfg!(windows) {
            PathBuf::from(r"C:\elsewhere\new.md")
        } else {
            PathBuf::from("/elsewhere/new.md")
        };

        d.push(WatchEvent::Rename {
            from: from.clone(),
            to: outside,
        });

        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: from,
                op: PendingOp::Remove
            }],
            "只有旧名在监听内，应只产生一条 Remove"
        );
    }

    #[test]
    fn water_level_triggers_forced_flush() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);

        let mut forced = false;
        for i in 0..WATER_LEVEL {
            forced = d.push(WatchEvent::Upsert(under(&r, &format!("f{i}.md"))));
        }
        assert!(
            forced,
            "攒到水位阈值时最后一次 push 应返回 true 提示强制刷批"
        );
        assert_eq!(d.len(), WATER_LEVEL);

        // 水位以下不触发
        let mut d2 = Debouncer::new(vec![r.clone()]);
        let mut forced2 = false;
        for i in 0..(WATER_LEVEL - 1) {
            forced2 = d2.push(WatchEvent::Upsert(under(&r, &format!("g{i}.md"))));
        }
        assert!(!forced2, "水位以下不应触发强制刷批");
    }

    #[test]
    fn remove_dir_maps_to_remove_tree() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let dir = under(&r, "sub");
        d.push(WatchEvent::RemoveDir(dir.clone()));
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: dir,
                op: PendingOp::RemoveTree
            }]
        );
    }

    /// UpsertDir 只是个标记，防抖队列原样记成 UpsertTree，不在这一层展开成
    /// 具体文件——真正的 walk 挪到了消费侧（`IndexUpdater::apply`），这里只
    /// 验证标记本身的合并语义。
    #[test]
    fn upsert_dir_maps_to_upsert_tree() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let dir = under(&r, "moved-in-dir");
        d.push(WatchEvent::UpsertDir(dir.clone()));
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: dir,
                op: PendingOp::UpsertTree
            }]
        );
    }

    #[test]
    fn remove_dir_then_file_upsert_upgrades_to_replace_tree_with_file() {
        let r = root();
        let mut d = Debouncer::new(vec![r.clone()]);
        let foo = under(&r, "foo");
        let child = foo.join("bar.rs");

        // 500ms 窗口内：子文件改动 -> 目录被删 -> 同路径变成普通文件
        d.push(WatchEvent::Upsert(child));
        d.push(WatchEvent::RemoveDir(foo.clone()));
        d.push(WatchEvent::Upsert(foo.clone()));

        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: foo.clone(),
                op: PendingOp::ReplaceTreeWithFile,
            }],
            "RemoveDir -> Upsert 同路径应升级为 ReplaceTreeWithFile 并收拢已删子路径事件"
        );

        // 若紧接着新创建的普通文件也在同窗口被删，仍须保留 RemoveTree 以清理旧目录子树！
        d.push(WatchEvent::RemoveDir(foo.clone()));
        d.push(WatchEvent::Upsert(foo.clone()));
        d.push(WatchEvent::Remove(foo.clone()));
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: foo.clone(),
                op: PendingOp::RemoveTree,
            }]
        );

        // 提交失败 requeue 时若期间新到了同路径普通文件 Upsert，也应升级为 ReplaceTreeWithFile。
        d.push(WatchEvent::Upsert(foo.clone()));
        d.requeue(vec![PendingChange {
            path: foo.clone(),
            op: PendingOp::RemoveTree,
        }]);
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: foo,
                op: PendingOp::ReplaceTreeWithFile,
            }]
        );
    }

    #[cfg(windows)]
    #[test]
    fn in_scope_and_merge_handle_windows_case_and_verbatim_prefix() {
        let mut d = Debouncer::new(vec![PathBuf::from(r"C:\Work\MyApp")]);
        d.push(WatchEvent::Rename {
            from: PathBuf::from(r"\\?\c:\work\myapp\old.rs"),
            to: PathBuf::from(r"C:\Work\MyAppOther\new.rs"),
        });
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: PathBuf::from(r"\\?\c:\work\myapp\old.rs"),
                op: PendingOp::Remove,
            }],
            "大小写与 \\\\?\\ 前缀不同的根内路径应命中 in_scope，同前缀兄弟目录 MyAppOther 必须排除"
        );

        // Windows 下先删小写目录 `foo` 再建大写同名文件 `Foo`：必须合并成单条 ReplaceTreeWithFile（绝不能因 ASCII 排序先加后删！）
        d.push(WatchEvent::RemoveDir(PathBuf::from(r"C:\Work\MyApp\foo")));
        d.push(WatchEvent::Upsert(PathBuf::from(r"C:\Work\MyApp\Foo")));
        assert_eq!(
            d.drain(),
            vec![PendingChange {
                path: PathBuf::from(r"C:\Work\MyApp\Foo"),
                op: PendingOp::ReplaceTreeWithFile,
            }]
        );
    }
}
