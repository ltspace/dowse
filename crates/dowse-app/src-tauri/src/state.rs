use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dowse::Searcher;

struct CachedSearcher {
    index_dir: PathBuf,
    active_dir: PathBuf,
    searcher: Arc<Searcher>,
}

/// 索引 reader 常驻内存——这是 80ms 搜索预算的底气，每次搜索都开新 reader
/// 划不来。按 `(index_dir, active_dir)` 缓存 `Arc<Searcher>`：
/// - 锁内只做微秒级比对与 `Arc::clone`，大文件 `preview` 分词不再阻塞并发 `search` 与托盘刷新；
/// - 外部 CLI 首次建库或执行代际切换后，`active_tantivy_dir` 变化会自动先释放旧 `Arc<Searcher>`
///   再重开新代际更新缓存。
pub struct SearchState(Mutex<Option<CachedSearcher>>);

impl Default for SearchState {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchState {
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// 启动时尝试打开已有索引；打不开（没建过/损坏）不算错误，留空即可。
    pub fn load_initial() -> Self {
        let state = Self::new();
        if let Ok(dir) = crate::config::index_dir() {
            let _ = state.acquire(&dir);
        }
        state
    }

    /// 按当前配置的 `index_dir` 获取共享只读 `Arc<Searcher>`。
    pub fn acquire_current(&self) -> Option<Arc<Searcher>> {
        let dir = crate::config::index_dir().ok()?;
        self.acquire(&dir)
    }

    /// 比对 `dowse::active_tantivy_dir(index_dir)` 获取或自动重开 `Arc<Searcher>`。
    pub fn acquire(&self, index_dir: &Path) -> Option<Arc<Searcher>> {
        let active_dir = match dowse::active_tantivy_dir(index_dir) {
            Ok(dir) => dir,
            Err(_) => {
                self.clear();
                return None;
            }
        };

        let had_stale = {
            let mut guard = self.0.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.as_ref()
                && entry.index_dir == index_dir
                && entry.active_dir == active_dir
            {
                return Some(Arc::clone(&entry.searcher));
            }
            // 先释放旧代际 Arc<Searcher>（归还旧 mmap 句柄），再在锁外打开新 Searcher。
            guard.take().is_some()
        };

        if had_stale {
            let _ = dowse::cleanup_stale_generations(index_dir);
        }

        let opened = Arc::new(Searcher::open(index_dir).ok()?);
        let mut guard = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.as_ref()
            && existing.index_dir == index_dir
            && existing.active_dir == active_dir
        {
            return Some(Arc::clone(&existing.searcher));
        }
        *guard = Some(CachedSearcher {
            index_dir: index_dir.to_path_buf(),
            active_dir,
            searcher: Arc::clone(&opened),
        });
        Some(opened)
    }

    pub fn replace(&self, index_dir: &Path, searcher: Searcher) {
        let active_dir =
            dowse::active_tantivy_dir(index_dir).unwrap_or_else(|_| index_dir.to_path_buf());
        let mut guard = self.0.lock().unwrap_or_else(|p| p.into_inner());
        *guard = Some(CachedSearcher {
            index_dir: index_dir.to_path_buf(),
            active_dir,
            searcher: Arc::new(searcher),
        });
    }

    /// 释放当前 `Searcher` 及其 mmap 句柄（例如迁移到空白新存储位置时）。
    pub fn clear(&self) {
        let mut guard = self.0.lock().unwrap_or_else(|p| p.into_inner());
        *guard = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            crate::enable_fast_test_walkdir();
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("dowse-state-test-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn acquire_auto_opens_initial_build_reuses_arc_and_reopens_on_generation_switch() {
        let sandbox = TempDir::new("gen-reopen");
        let index_dir = sandbox.0.join("index");
        let docs_dir = sandbox.0.join("docs");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let state = SearchState::new();
        assert!(state.acquire(&index_dir).is_none());

        // 模拟外部 CLI 首次建库：桌面端无需重启即可自动发现并打开 Searcher。
        std::fs::write(docs_dir.join("v1.md"), "alpha generation token").unwrap();
        dowse::rebuild_index(&index_dir, &docs_dir).unwrap();

        let s1 = state.acquire(&index_dir).expect("should auto-open v1");
        let s1_again = state.acquire(&index_dir).expect("should hit cache");
        assert!(Arc::ptr_eq(&s1, &s1_again));
        assert_eq!(s1.search("alpha", 10).unwrap().len(), 1);
        drop(s1);
        drop(s1_again);

        // 模拟外部 CLI 执行代际全量重建：active_tantivy_dir 变化后自动释放旧代并重开新代。
        std::fs::remove_file(docs_dir.join("v1.md")).unwrap();
        std::fs::write(docs_dir.join("v2.md"), "bravo generation token").unwrap();
        dowse::rebuild_index(&index_dir, &docs_dir).unwrap();

        let s2 = state.acquire(&index_dir).expect("should auto-reopen v2");
        assert_eq!(s2.search("alpha", 10).unwrap().len(), 0);
        assert_eq!(s2.search("bravo", 10).unwrap().len(), 1);
    }
}
