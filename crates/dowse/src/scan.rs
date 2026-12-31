//! 多个线程一起列目录，找出该收录的文件。
//!
//! 每个目录只列一次，忽略规则跟着目录一层层往下传，不用为每个文件重新解析路径。

use std::any::Any;
use std::fs::DirEntry;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};

use crate::ignore_rules::{DirIgnore, IgnoreMatcher};
use crate::rules::IndexRules;

/// 接收方来不及处理时，最多攒这么多批。
const MAX_WAITING_BATCHES: usize = 256;
/// 一批最多这么多个文件，免得一个巨大的目录让接收方干等。
const MAX_BATCH: usize = 1000;

const MAX_THREADS: usize = 8;
/// 机械硬盘上再多磁头就来回跑，反而更慢。
const SPINNING_DISK_THREADS: usize = 2;

struct Dir {
    path: PathBuf,
    ignore: DirIgnore,
}

struct Queue {
    dirs: Vec<Dir>,
    /// 正在列目录的线程数：都闲着而且没有待列的目录，才算扫完。
    busy: usize,
}

type Batch<T> = Result<Vec<T>, Box<dyn Any + Send>>;

struct Shared<F> {
    queue: Mutex<Queue>,
    changed: Condvar,
    abandoned: AtomicBool,
    rules: Arc<IndexRules>,
    keep: F,
}

/// 扫 `root` 用几个线程：CPU 线程数的四分之一。
fn thread_count(root: &Path) -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = (cpus / 4).clamp(1, MAX_THREADS);
    if threads > SPINNING_DISK_THREADS && crate::volume::is_on_spinning_disk(root) {
        return SPINNING_DISK_THREADS;
    }
    threads
}

/// 正在进行的扫描。每次给出一批文件，目录之间没有固定顺序；空批也会给出，好让调用方
/// 有机会看停止信号。提前丢掉它，线程会自己退出。
pub(crate) struct Scan<T> {
    batches: Receiver<Batch<T>>,
    abandon: Arc<dyn Fn() + Send + Sync>,
}

/// 扫描 `start` 下该收录的文件，每个都交给 `keep`（在扫描线程里运行）决定留什么。
///
/// `scope_root` 是 `.gitignore` / `.dowseignore` 的作用域起点，见
/// [`IgnoreMatcher::with_global_patterns`]。
pub(crate) fn scan<T, F>(
    start: &Path,
    scope_root: &Path,
    rules: Arc<IndexRules>,
    respect_gitignore: bool,
    keep: F,
) -> Scan<T>
where
    T: Send + 'static,
    F: Fn(PathBuf) -> Option<T> + Send + Sync + 'static,
{
    let threads = thread_count(start);
    scan_with_threads(threads, start, scope_root, rules, respect_gitignore, keep)
}

fn scan_with_threads<T, F>(
    threads: usize,
    start: &Path,
    scope_root: &Path,
    rules: Arc<IndexRules>,
    respect_gitignore: bool,
    keep: F,
) -> Scan<T>
where
    T: Send + 'static,
    F: Fn(PathBuf) -> Option<T> + Send + Sync + 'static,
{
    let (sender, batches) = sync_channel(MAX_WAITING_BATCHES);
    let mut dirs = Vec::new();
    if !crate::cloud::should_skip_path(start, &rules) {
        if start.is_file() {
            // 通道还空着，不会卡住。
            let _ = sender.send(Ok(keep(start.to_path_buf()).into_iter().collect()));
        } else {
            let matcher = IgnoreMatcher::with_global_patterns(
                scope_root,
                respect_gitignore,
                &rules.ignore_patterns,
            );
            dirs.extend(matcher.enter(start).map(|ignore| Dir {
                path: start.to_path_buf(),
                ignore,
            }));
        }
    }
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue { dirs, busy: 0 }),
        changed: Condvar::new(),
        abandoned: AtomicBool::new(false),
        rules,
        keep,
    });
    for _ in 0..threads {
        let (shared, sender) = (shared.clone(), sender.clone());
        std::thread::spawn(move || shared.run(&sender));
    }
    Scan {
        batches,
        abandon: Arc::new(move || shared.abandon()),
    }
}

impl<F> Shared<F> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn abandon(&self) {
        // 在锁里改，等着的线程才不会错过。
        let _queue = self.lock();
        self.abandoned.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    /// 下一个要列的目录；全部扫完或者没人要结果了返回 `None`。
    fn next_dir(&self) -> Option<Dir> {
        let mut queue = self
            .changed
            .wait_while(self.lock(), |queue| {
                queue.dirs.is_empty() && queue.busy > 0 && !self.abandoned.load(Ordering::Relaxed)
            })
            .unwrap_or_else(|e| e.into_inner());
        if self.abandoned.load(Ordering::Relaxed) {
            return None;
        }
        let dir = queue.dirs.pop()?;
        queue.busy += 1;
        Some(dir)
    }

    fn dir_done(&self, found: Vec<Dir>) {
        let mut queue = self.lock();
        // 后进先出，倒着放才能按原来的顺序往下走。
        queue.dirs.extend(found.into_iter().rev());
        queue.busy -= 1;
        self.changed.notify_all();
    }

    fn run<T>(&self, sender: &SyncSender<Batch<T>>)
    where
        F: Fn(PathBuf) -> Option<T>,
    {
        while let Some(dir) = self.next_dir() {
            // 出错必须让接收方知道：少报的文件会被当成已删除。
            let listed = catch_unwind(AssertUnwindSafe(|| self.list(dir, sender)));
            let (found, batch) = match listed {
                Ok((found, batch)) => (found, Ok(batch)),
                Err(panic) => (Vec::new(), Err(panic)),
            };
            self.dir_done(found);
            if sender.send(batch).is_err() {
                return self.abandon();
            }
        }
    }

    /// 列一个目录，返回要继续往下走的子目录和最后一批文件。
    fn list<T>(&self, mut dir: Dir, sender: &SyncSender<Batch<T>>) -> (Vec<Dir>, Vec<T>)
    where
        F: Fn(PathBuf) -> Option<T>,
    {
        let (mut found, mut batch) = (Vec::new(), Vec::new());
        let Ok(entries) = std::fs::read_dir(&dir.path) else {
            return (found, batch);
        };
        let entries: Vec<(DirEntry, String)> = entries
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (entry, name)
            })
            .collect();
        dir.ignore
            .load(&dir.path, entries.iter().map(|(_, name)| name.as_str()));
        for (entry, name) in entries {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            // 符号链接和目录联接点不跟随；没下载的云盘文件碰都不碰。
            if kind.is_symlink()
                || (self.rules.skip_cloud_placeholders
                    && crate::cloud::entry_is_cloud_placeholder(&entry))
            {
                continue;
            }
            if kind.is_dir() {
                if !self.rules.is_dir_excluded(&name) && !dir.ignore.is_ignored(&name, true) {
                    found.push(Dir {
                        path: entry.path(),
                        ignore: dir.ignore.child(&name),
                    });
                }
            } else if kind.is_file() && !dir.ignore.is_ignored(&name, false) {
                batch.extend((self.keep)(entry.path()));
                if batch.len() >= MAX_BATCH && sender.send(Ok(std::mem::take(&mut batch))).is_err()
                {
                    return (Vec::new(), batch);
                }
            }
        }
        (found, batch)
    }
}

impl<T> Iterator for Scan<T> {
    type Item = Vec<T>;

    fn next(&mut self) -> Option<Vec<T>> {
        match self.batches.recv().ok()? {
            Ok(batch) => Some(batch),
            Err(panic) => resume_unwind(panic),
        }
    }
}

impl<T> Drop for Scan<T> {
    fn drop(&mut self) {
        (self.abandon)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, content) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    fn names(root: &Path, start: &Path, rules: IndexRules) -> Vec<String> {
        let gitignore = rules.respect_gitignore;
        let base = start.to_path_buf();
        let mut names: Vec<String> = scan(start, root, Arc::new(rules), gitignore, move |path| {
            let rel = path.strip_prefix(&base).unwrap().to_string_lossy();
            Some(rel.replace('\\', "/"))
        })
        .flatten()
        .collect();
        names.sort();
        names
    }

    /// 新的逐层判断要跟按完整路径判断的 [`IgnoreMatcher`] 结果一致。
    #[test]
    fn agrees_with_the_path_based_matcher() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let files = [
            "a.log",
            "keep.log",
            "src/a.log",
            "src/deep/b.txt",
            "src/deep/Build/c.txt",
            "build/d.txt",
            "docs/build/e.txt",
            "docs/x/y/f.md",
            "docs/g.tmp",
            "docs/h.TMP",
            "only/here/i.txt",
            "other/only/here/j.txt",
            "min.js",
            "lib/a.min.js",
            "lib/keep.min.js",
        ];
        write(&root, &files.map(|name| (name, "x")));
        write(
            &root,
            &[
                (
                    ".gitignore",
                    "*.log\n!keep.log\n/build/\nonly/here\ndocs/**/f.md\n",
                ),
                ("src/.gitignore", "!a.log\nBuild/\n"),
                ("docs/.gitignore", "*.tmp\n"),
                ("docs/.dowseignore", "!h.tmp\n"),
                ("lib/.dowseignore", "!keep.min.js\n"),
            ],
        );
        for respect_gitignore in [true, false] {
            let rules = IndexRules {
                respect_gitignore,
                ignore_patterns: vec!["*.min.js".into()],
                ..IndexRules::default()
            };
            let mut matcher = IgnoreMatcher::with_global_patterns(
                &root,
                respect_gitignore,
                &rules.ignore_patterns,
            );
            let mut expected: Vec<String> = files
                .iter()
                .filter(|name| !matcher.is_ignored(&root.join(name), false))
                .map(|name| name.to_string())
                .collect();
            expected.sort();
            let found: Vec<String> = names(&root, &root, rules.clone())
                .into_iter()
                .filter(|name| !name.ends_with("ignore"))
                .collect();
            assert_eq!(found, expected);
            assert!(found.len() > 5 && found.len() < files.len(), "{found:?}");
        }
        // 从子目录开始扫，上层的规则照样算数。
        let rules = IndexRules {
            respect_gitignore: true,
            ..IndexRules::default()
        };
        assert_eq!(
            names(&root, &root.join("src"), rules.clone()),
            [".gitignore", "a.log", "deep/b.txt"]
        );
        assert!(names(&root, &root.join("build"), rules).is_empty());
    }

    #[test]
    fn finds_every_file_with_any_number_of_threads() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..60 {
            write(
                dir.path(),
                &[(&format!("{}/{}/{i}.txt", i % 7, i % 3), "x")],
            );
        }
        for threads in [1, 2, 16] {
            let rules = Arc::new(IndexRules::default());
            let found = scan_with_threads(threads, dir.path(), dir.path(), rules, false, Some);
            assert_eq!(found.flatten().count(), 60);
        }
    }

    #[test]
    #[should_panic(expected = "broken file")]
    fn a_panic_reaches_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &[("a/b.txt", "x")]);
        let rules = Arc::new(IndexRules::default());
        scan::<(), _>(dir.path(), dir.path(), rules, false, |_| {
            panic!("broken file")
        })
        .count();
    }

    #[test]
    fn dropping_the_scan_stops_its_threads() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..MAX_WAITING_BATCHES * 2 {
            std::fs::create_dir(dir.path().join(i.to_string())).unwrap();
        }
        let alive = Arc::new(());
        let held = alive.clone();
        let rules = Arc::new(IndexRules::default());
        let mut scan = scan(dir.path(), dir.path(), rules, false, move |path| {
            let _ = &held;
            Some(path)
        });
        assert!(scan.next().is_some());
        drop(scan);
        for _ in 0..500 {
            if Arc::strong_count(&alive) == 1 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("scan threads are still running");
    }
}
