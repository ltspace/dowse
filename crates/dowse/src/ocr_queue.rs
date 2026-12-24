//! 图片的 OCR 待处理/已处理状态，随索引目录持久化在
//! `<index_dir>-ocr-queue.json`。[`OcrQueue`] 按索引目录在进程内单例复用
//! （[`OcrQueue::for_index_dir`]），供全量重建、启动对账、增量更新、OCR
//! worker 池共享同一份内存状态——各自独立开一份会导致后写的覆盖先写的进度。
//! 已处理的识别结果连同内容一起缓存，避免全量重建时把所有图片重新 OCR 一遍。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// 一条待处理记录：入队时的 (mtime, size)。worker 处理完之后拿当时的三元组去核对——
/// 如果文件在排队期间又变了，仍然按最新状态重新识别（见 OcrQueue::enqueue 的覆盖语义）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Stat {
    mtime: i64,
    size: u64,
}

/// OCR 队列缓存格式版本：
/// - `0`（缺省，v1.2.1 及之前）：不区分"识别成功但图片确实无文字"与"读取/识别出错"，
///   旧版空内容条目可能是隐藏文件读取失败造成的脏缓存（Issue #72），加载时自动失效，
///   文件仍在磁盘上则重新入队验证一次。
/// - `1`：每条 `processed` 显式带 `outcome`（`Ok` / `Failed`），仅 `Ok` 命中缓存。
/// - `2`：升级支持超大图/长截图切片 OCR 后，自动重排旧版 `Failed` 条目一次性重试，
///   并配合 `reconcile` 不再反复重排未改变的 `Failed` 文件。
const OCR_CACHE_VERSION: u32 = 2;

/// 一条已处理记录的结果类型：把"真无文字"与"读取/识别出错"彻底分开。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OcrOutcome {
    /// OCR 引擎成功返回（即便识别结果为空字符串，也表示图片确实没有文字）。
    Ok,
    /// 图片打开/解码/识别出错。当次不再放回 pending 以防损坏文件死循环，
    /// 但不命中 `cached_content`，重建/补扫时会自动重新尝试。
    Failed,
}

fn default_outcome_ok() -> OcrOutcome {
    OcrOutcome::Ok
}

/// 一条已处理记录：连同识别结果（双形态清洗后的 content）一起缓存。全量重建索引会
/// 把 tantivy 索引整个删掉重建，如果没有这份缓存，每次重建都要把所有图片重新 OCR
/// 一遍——量级上完全不可接受，所以"已处理"不只是个布尔标记，要把内容也存住。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Processed {
    mtime: i64,
    size: u64,
    content: String,
    #[serde(default = "default_outcome_ok")]
    outcome: OcrOutcome,
}

/// 落盘/加载的完整状态。用 String 而不是 PathBuf 做 map key——PathBuf 在 Windows
/// 上含反斜杠，直接当 serde_json 的 map key类型没问题，但 String 是这个代码库
/// 一贯的路径序列化方式（tantivy 的 path 字段也是存 to_string_lossy 的结果），
/// 保持一致，也省得依赖 PathBuf 的 Serialize 在 map key 位置的实现细节。
#[derive(Debug, Serialize, Deserialize)]
struct QueueState {
    #[serde(default)]
    cache_version: u32,
    #[serde(default)]
    pending: HashMap<String, Stat>,
    #[serde(default)]
    processed: HashMap<String, Processed>,
}

impl Default for QueueState {
    fn default() -> Self {
        Self {
            cache_version: OCR_CACHE_VERSION,
            pending: HashMap::new(),
            processed: HashMap::new(),
        }
    }
}

fn key_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 单例注册表的查找 key：规范化掉 `\\?\`/`\\?\UNC\` 前缀，让不同写法的
/// 同一个索引目录路径落到同一个单例上（见 `for_index_dir` 的不变量说明）。
fn registry_key(index_dir: &Path) -> PathBuf {
    PathBuf::from(crate::display_path(&index_dir.to_string_lossy()))
}

/// OCR 队列：图片的 (path,mtime,size) 待处理表 + 已处理结果缓存，随索引目录持久化
/// 在 `<index_dir>-ocr-queue.json`（跟 meta.rs 的 `<index_dir>-meta.json` 同一个
/// "索引目录旁的兄弟文件"套路，不塞进 tantivy 自己管理的索引目录里）。
///
/// 进程内按 index_dir 单例复用（见 for_index_dir）：rebuild_index、reconcile、
/// 增量更新（IndexUpdater::apply）、OCR worker 池，这四处调用方全部共享同一份
/// 内存状态。如果各自独立开一份再各自落盘，后写的会把先写的进度覆盖掉——
/// 队列持久化的意义就没了。
pub struct OcrQueue {
    index_dir: PathBuf,
    state: Mutex<QueueState>,
}

static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<OcrQueue>>>> = OnceLock::new();

impl OcrQueue {
    /// 取（或首次创建）某个索引目录对应的进程内单例。第一次调用时从磁盘加载已持久化
    /// 的状态；磁盘上没有（旧索引、或者这是第一次跑 M4 之后的代码）就是空队列，不算错误。
    ///
    /// 不变量：单例注册表按**规范化后**的路径（剥掉 `\\?\`/`\\?\UNC\` 扩展长度
    /// 前缀，见 [`crate::display_path`]）去重。同一个索引目录可能被不同调用方
    /// 用不同的路径语法传进来——比如 `E:\index` 和 `Path::canonicalize()` 在
    /// Windows 上天生带前缀的 `\\?\E:\index`，两者指向磁盘上同一个目录。如果
    /// key 原样比较，会各建出一份独立的 `OcrQueue`，谁后 `save()` 就把谁的
    /// 进度覆盖掉。只有 map 的 key 做规范化；存进单例本体、参与文件 IO 的
    /// `index_dir` 字段仍然是第一次创建它的调用方传入的原始路径——长路径场景
    /// 要靠 `\\?\` 前缀绕开 Win32 MAX_PATH，不能剥。
    pub fn for_index_dir(index_dir: &Path) -> Arc<OcrQueue> {
        let registry = REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
        let key = registry_key(index_dir);
        let mut map = registry.lock().expect("ocr queue registry mutex poisoned");
        if let Some(existing) = map.get(&key) {
            return existing.clone();
        }
        let state = load_state(index_dir);
        let queue = Arc::new(OcrQueue {
            index_dir: index_dir.to_path_buf(),
            state: Mutex::new(state),
        });
        map.insert(key, queue.clone());
        queue
    }

    /// 将指定索引目录从进程内单例表驱逐。
    ///
    /// 存储目录迁移后旧位置会被清理；驱逐旧单例可保证后续若用户又把存储目录迁回
    /// 同一路径时，不会读到迁移前残留在内存里的陈旧队列状态（Issue #71）。
    pub fn evict(index_dir: &Path) {
        if let Some(registry) = REGISTRY.get() {
            let key = registry_key(index_dir);
            registry
                .lock()
                .expect("ocr queue registry mutex poisoned")
                .remove(&key);
        }
    }

    /// 若该路径在给定 (mtime,size) 下已经**成功**识别过，返回缓存的双形态 content，
    /// 免去重新 OCR——全量重建索引时最常走到这条路径。
    ///
    /// 上次出错记为 `OcrOutcome::Failed` 的条目**不会**命中缓存，保证文件恢复可读
    /// 或程序升级后重建/补扫能自动重试。
    pub(crate) fn cached_content(&self, path: &Path, mtime: i64, size: u64) -> Option<String> {
        let state = self.state.lock().expect("ocr queue mutex poisoned");
        state
            .processed
            .get(&key_of(path))
            .filter(|p| p.outcome == OcrOutcome::Ok && p.mtime == mtime && p.size == size)
            .map(|p| p.content.clone())
    }

    /// 把一张图片放进待处理队列（worker 池后台消化）。已经在 pending 里的同路径
    /// 会被新的 (mtime,size) 覆盖——文件在排队等待期间又变了，以最新状态为准。
    /// 若该路径之前记过 `Failed`，一并清掉旧失败记录，等待本次重新识别覆盖。
    pub(crate) fn enqueue(&self, path: PathBuf, mtime: i64, size: u64) {
        let mut state = self.state.lock().expect("ocr queue mutex poisoned");
        let key = key_of(&path);
        if state
            .processed
            .get(&key)
            .is_some_and(|p| p.outcome == OcrOutcome::Failed)
        {
            state.processed.remove(&key);
        }
        state.pending.insert(key, Stat { mtime, size });
    }

    /// 判断给定路径在相同 `(mtime, size)` 下是否已处于待处理队列中。
    pub(crate) fn is_pending(&self, path: &Path, mtime: i64, size: u64) -> bool {
        let state = self.state.lock().expect("ocr queue mutex poisoned");
        state
            .pending
            .get(&key_of(path))
            .is_some_and(|s| s.mtime == mtime && s.size == size)
    }

    /// 判断给定路径在相同 `(mtime, size)` 下是否已记录为识别失败（避免 `reconcile`
    /// 每次启动都无限重排同一个损坏/不可读文件；文件变更或主动重建仍会重试）。
    pub(crate) fn is_failed(&self, path: &Path, mtime: i64, size: u64) -> bool {
        let state = self.state.lock().expect("ocr queue mutex poisoned");
        state
            .processed
            .get(&key_of(path))
            .is_some_and(|p| p.outcome == OcrOutcome::Failed && p.mtime == mtime && p.size == size)
    }

    /// 若给定路径当前还在 `pending` 中，将其移除（例如文件被删除，或扫描件 PDF 被覆盖为带原生文本层的 PDF）。
    pub(crate) fn cancel_pending(&self, path: &Path) -> bool {
        let mut state = self.state.lock().expect("ocr queue mutex poisoned");
        state.pending.remove(&key_of(path)).is_some()
    }

    /// worker 取一项待处理。空队列返回 None，调用方自己决定要不要小睡。
    pub(crate) fn pop_pending(&self) -> Option<(PathBuf, i64, u64)> {
        let mut state = self.state.lock().expect("ocr queue mutex poisoned");
        let key = state.pending.keys().next().cloned()?;
        let stat = state.pending.remove(&key)?;
        Some((PathBuf::from(key), stat.mtime, stat.size))
    }

    /// 待处理项数，给 CLI 的 drain_ocr_queue 判断"清空了没"用。
    pub fn pending_len(&self) -> usize {
        self.state
            .lock()
            .expect("ocr queue mutex poisoned")
            .pending
            .len()
    }

    /// worker **成功**识别完一张图片后回填：写进 processed 缓存（空字符串代表
    /// "识别成功但确实无文字"，同样不再重复 OCR）。
    pub(crate) fn mark_processed(&self, path: PathBuf, mtime: i64, size: u64, content: String) {
        let mut state = self.state.lock().expect("ocr queue mutex poisoned");
        state.processed.insert(
            key_of(&path),
            Processed {
                mtime,
                size,
                content,
                outcome: OcrOutcome::Ok,
            },
        );
    }

    /// worker 打开/解码/识别出错时记录失败态：不会立即重新入队（防损坏图片死循环），
    /// 但 `cached_content` 不会命中它，下次重建或重新补扫会自动重试（Issue #72）。
    pub(crate) fn mark_failed(&self, path: PathBuf, mtime: i64, size: u64) {
        let mut state = self.state.lock().expect("ocr queue mutex poisoned");
        state.processed.insert(
            key_of(&path),
            Processed {
                mtime,
                size,
                content: String::new(),
                outcome: OcrOutcome::Failed,
            },
        );
    }

    /// 落盘。rebuild_index/reconcile 批量入队后各调一次；IndexUpdater::apply 在
    /// 一批增量里确实碰到过图片时也调一次；worker 每处理完一张图也调一次——
    /// 一次 JSON 序列化的代价远小于一次 OCR 识别（百毫秒级），可以接受。
    pub fn save(&self) -> Result<()> {
        let state = self.state.lock().expect("ocr queue mutex poisoned");
        save_state(&self.index_dir, &state)
    }

    /// 按当前扫描根裁剪队列：不落在 `roots` 任一根之下、或者对应文件已经不在
    /// 磁盘上的 pending/processed 条目一律丢弃。
    ///
    /// 这个队列是进程级单例（见 [`Self::for_index_dir`]），rebuild_index 每次
    /// 全量重建时会把内存里已有的历史条目原样存回——如果目标目录换过、或者
    /// 有文件在两次重建之间被删掉，这些条目没有任何清理路径，只增不减、永久
    /// 堆积。rebuild_index 在最终落盘前调用这个方法压实一次。
    pub fn compact(&self, roots: &[PathBuf]) {
        let mut state = self.state.lock().expect("ocr queue mutex poisoned");
        let keep = |key: &String| -> bool {
            let path = Path::new(key);
            roots.iter().any(|r| path.starts_with(r)) && crate::cloud::path_exists_no_follow(path)
        };
        state.pending.retain(|key, _| keep(key));
        state.processed.retain(|key, _| keep(key));
    }
}

fn queue_path(index_dir: &Path) -> PathBuf {
    let stem = index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index");
    index_dir.with_file_name(format!("{stem}-ocr-queue.json"))
}

/// 升级旧版（`cache_version < OCR_CACHE_VERSION`）OCR 缓存：
/// - `v0 -> v1`：非空识别结果保留并标为 `Ok`，空内容条目失效并在文件存在时重新入队；
/// - `v1 -> v2`：保留全部 `Ok` 条目，仅将旧版 `Failed` 条目重新入队重试一次（例如升级
///   支持长截图切片 OCR 后自动补扫之前因 `MaxImageDimension` 失败的长图）。
fn migrate_legacy_state(state: &mut QueueState) {
    if state.cache_version >= OCR_CACHE_VERSION {
        return;
    }
    let mut requeue = Vec::new();
    if state.cache_version == 0 {
        state.processed.retain(|key, entry| {
            if !entry.content.is_empty() {
                entry.outcome = OcrOutcome::Ok;
                true
            } else {
                let path = Path::new(key);
                if crate::cloud::path_exists_no_follow(path)
                    && !crate::cloud::is_cloud_placeholder_path(path)
                {
                    requeue.push((
                        key.clone(),
                        Stat {
                            mtime: entry.mtime,
                            size: entry.size,
                        },
                    ));
                }
                false
            }
        });
    } else {
        state.processed.retain(|key, entry| {
            if entry.outcome == OcrOutcome::Failed {
                let path = Path::new(key);
                if crate::cloud::path_exists_no_follow(path)
                    && !crate::cloud::is_cloud_placeholder_path(path)
                {
                    requeue.push((
                        key.clone(),
                        Stat {
                            mtime: entry.mtime,
                            size: entry.size,
                        },
                    ));
                }
                false
            } else {
                true
            }
        });
    }
    for (key, stat) in requeue {
        state.pending.entry(key).or_insert(stat);
    }
    state.cache_version = OCR_CACHE_VERSION;
}

/// 读取失败（文件不存在/损坏）一律按空队列处理，不往外传错误——OCR 队列状态
/// 只是个"能省则省"的进度缓存，丢了大不了重新识别一遍，不该拖累索引整体可用性。
fn load_state(index_dir: &Path) -> QueueState {
    let path = queue_path(index_dir);
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<QueueState>(&bytes) {
            Ok(mut state) => {
                migrate_legacy_state(&mut state);
                state
            }
            Err(err) => {
                crate::diag::log_warn(
                    "ocr",
                    format!(
                        "OCR 队列状态解析失败，按空队列处理 {}: {err}",
                        crate::display_path(&path.to_string_lossy())
                    ),
                );
                QueueState::default()
            }
        },
        Err(_) => QueueState::default(),
    }
}

fn save_state(index_dir: &Path, state: &QueueState) -> Result<()> {
    let path = queue_path(index_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(state)?;
    std::fs::write(&path, bytes).context("写 OCR 队列状态失败")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load_state_round_trips_pending_and_processed() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");

        let mut state = QueueState::default();
        state
            .pending
            .insert("C:\\shots\\a.png".to_string(), Stat { mtime: 1, size: 2 });
        state.processed.insert(
            "C:\\shots\\b.png".to_string(),
            Processed {
                mtime: 3,
                size: 4,
                content: "识别到的文字".to_string(),
                outcome: OcrOutcome::Ok,
            },
        );
        save_state(&index_dir, &state).unwrap();

        let loaded = load_state(&index_dir);
        assert_eq!(loaded.pending.len(), 1);
        assert_eq!(loaded.pending["C:\\shots\\a.png"].mtime, 1);
        assert_eq!(loaded.processed["C:\\shots\\b.png"].content, "识别到的文字");
    }

    /// 文件不存在（第一次跑 M4 代码的旧索引，或者压根还没有任何图片入过队）时
    /// 应该拿到空队列，而不是报错——这不该阻塞 rebuild_index/reconcile 正常工作。
    #[test]
    fn load_state_missing_file_returns_empty_queue() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("no-such-index");
        let state = load_state(&index_dir);
        assert!(state.pending.is_empty());
        assert!(state.processed.is_empty());
    }

    /// 同一个索引目录用两种路径写法（有无 `\\?\` 扩展长度前缀）传进来，应该
    /// 落到同一个单例上——不然后保存的会把先保存的进度覆盖掉（P3 审查项）。
    #[test]
    fn for_index_dir_normalizes_extended_prefix_to_same_singleton() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let prefixed = PathBuf::from(format!(r"\\?\{}", index_dir.display()));

        let a = OcrQueue::for_index_dir(&index_dir);
        let b = OcrQueue::for_index_dir(&prefixed);

        assert!(
            Arc::ptr_eq(&a, &b),
            "两种路径写法应该命中同一个进程内单例，不能各建一份互相覆盖"
        );
    }

    /// 断点续传的核心链路：入队 -> worker 取走 -> 标记已处理 -> 缓存命中；
    /// stat 变了（文件改过）不该命中旧缓存，得重新识别。
    #[test]
    fn enqueue_pop_and_mark_processed_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let queue = OcrQueue::for_index_dir(&index_dir);

        let path = PathBuf::from("shot.png");
        queue.enqueue(path.clone(), 10, 20);
        assert_eq!(queue.pending_len(), 1);
        assert!(queue.cached_content(&path, 10, 20).is_none());

        let (popped_path, mtime, size) = queue.pop_pending().expect("队列非空应该能取出一项");
        assert_eq!(popped_path, path);
        assert_eq!((mtime, size), (10, 20));
        assert_eq!(queue.pending_len(), 0, "取走之后队列应该清空");

        queue.mark_processed(popped_path.clone(), mtime, size, "识别结果".to_string());
        assert_eq!(
            queue.cached_content(&popped_path, 10, 20).as_deref(),
            Some("识别结果")
        );
        assert!(
            queue.cached_content(&popped_path, 999, 20).is_none(),
            "stat 对不上不该命中缓存"
        );
    }

    /// 模拟"程序中途退出再启动"：save 之后不通过 for_index_dir（进程内单例会命中
    /// 内存缓存，绕不过磁盘），直接走底层 load_state 验证确实落了盘、断点数据还在。
    #[test]
    fn pending_progress_survives_save_and_reload_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");

        {
            let queue = OcrQueue::for_index_dir(&index_dir);
            queue.enqueue(PathBuf::from("a.png"), 1, 2);
            queue.enqueue(PathBuf::from("b.png"), 3, 4);
            let (path, mtime, size) = queue.pop_pending().unwrap();
            queue.mark_processed(path, mtime, size, "已识别".to_string());
            queue.save().unwrap();
        }

        let reloaded = load_state(&index_dir);
        assert_eq!(
            reloaded.pending.len(),
            1,
            "还剩一张没处理，应该还在 pending 里"
        );
        assert_eq!(
            reloaded.processed.len(),
            1,
            "已处理的那张应该被记住，重启不会重新识别"
        );
    }

    /// compact 应该只留下"落在给定根之下、且文件仍在磁盘上"的 pending 条目——
    /// 换过目标目录（root 之外）、或者文件已经被删掉的历史条目都该丢弃。
    #[test]
    fn compact_drops_pending_outside_roots_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();

        let kept = root.join("kept.png");
        std::fs::write(&kept, b"x").unwrap();
        let gone = root.join("gone.png");
        std::fs::write(&gone, b"x").unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, b"x").unwrap();

        let queue = OcrQueue::for_index_dir(&index_dir);
        queue.enqueue(kept.clone(), 1, 2);
        queue.enqueue(gone.clone(), 1, 2);
        queue.enqueue(outside.clone(), 1, 2);
        std::fs::remove_file(&gone).unwrap(); // 模拟"文件已删"

        queue.compact(std::slice::from_ref(&root));

        assert_eq!(
            queue.pending_len(),
            1,
            "只应保留 root 下、文件仍存在的 kept 一条"
        );
    }

    /// 同上，但针对已处理结果缓存（processed）：换目标目录/文件已删的旧
    /// 识别结果缓存也该被裁掉，不能永久占着。
    #[test]
    fn compact_drops_processed_cache_outside_roots_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();

        let kept = root.join("kept.png");
        std::fs::write(&kept, b"x").unwrap();
        let gone = root.join("gone.png");
        std::fs::write(&gone, b"x").unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, b"x").unwrap();

        let queue = OcrQueue::for_index_dir(&index_dir);
        queue.mark_processed(kept.clone(), 1, 2, "内容".to_string());
        queue.mark_processed(gone.clone(), 1, 2, "内容".to_string());
        queue.mark_processed(outside.clone(), 1, 2, "内容".to_string());
        std::fs::remove_file(&gone).unwrap();

        queue.compact(std::slice::from_ref(&root));

        assert!(
            queue.cached_content(&kept, 1, 2).is_some(),
            "root 下且文件仍在应保留缓存"
        );
        assert!(
            queue.cached_content(&gone, 1, 2).is_none(),
            "文件已删应丢弃缓存"
        );
        assert!(
            queue.cached_content(&outside, 1, 2).is_none(),
            "root 之外应丢弃缓存"
        );
    }

    #[test]
    fn failed_ocr_does_not_hit_cache_while_confirmed_empty_text_does() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let queue = OcrQueue::for_index_dir(&index_dir);

        let failed_img = dir.path().join("failed.png");
        let blank_img = dir.path().join("blank.png");

        queue.mark_failed(failed_img.clone(), 10, 20);
        queue.mark_processed(blank_img.clone(), 10, 20, String::new());
        queue.save().unwrap();

        assert!(
            queue.cached_content(&failed_img, 10, 20).is_none(),
            "识别失败的条目不该命中缓存，重建时应能重新尝试"
        );
        assert_eq!(
            queue.cached_content(&blank_img, 10, 20).as_deref(),
            Some(""),
            "确认识别成功但确实无文字的图片仍应命中空内容缓存"
        );

        // 重新从磁盘加载（v1 格式）：两种状态都必须保留，不把确认无字的图重排进 pending。
        let reloaded = load_state(&index_dir);
        assert_eq!(reloaded.cache_version, OCR_CACHE_VERSION);
        assert!(reloaded.pending.is_empty());
        assert_eq!(
            reloaded.processed[&key_of(&failed_img)].outcome,
            OcrOutcome::Failed
        );
        assert_eq!(
            reloaded.processed[&key_of(&blank_img)].outcome,
            OcrOutcome::Ok
        );
    }

    #[test]
    fn legacy_v0_empty_entries_invalidate_and_requeue_existing_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");

        let existing_empty = dir.path().join("hidden-poisoned.png");
        let existing_text = dir.path().join("recognized.png");
        let deleted_empty = dir.path().join("deleted.png");
        std::fs::write(&existing_empty, b"img").unwrap();
        std::fs::write(&existing_text, b"img").unwrap();

        // 构造 v1.2.1 遗留格式（无 cache_version、无 outcome）。
        let legacy_json = serde_json::json!({
            "pending": {},
            "processed": {
                key_of(&existing_empty): { "mtime": 100, "size": 3, "content": "" },
                key_of(&existing_text): { "mtime": 200, "size": 3, "content": "已有识别文本" },
                key_of(&deleted_empty): { "mtime": 300, "size": 3, "content": "" },
            }
        });
        std::fs::write(
            queue_path(&index_dir),
            serde_json::to_vec(&legacy_json).unwrap(),
        )
        .unwrap();

        let loaded = load_state(&index_dir);
        assert_eq!(loaded.cache_version, OCR_CACHE_VERSION);
        assert_eq!(
            loaded
                .processed
                .get(&key_of(&existing_text))
                .map(|p| p.content.as_str()),
            Some("已有识别文本"),
            "旧版非空识别缓存应完整保留"
        );
        assert!(
            !loaded.processed.contains_key(&key_of(&existing_empty)),
            "旧版空缓存应失效，不再阻断重新 OCR"
        );
        assert!(
            !loaded.processed.contains_key(&key_of(&deleted_empty)),
            "已删除文件的旧版空缓存也应清掉"
        );
        assert!(
            loaded.pending.contains_key(&key_of(&existing_empty)),
            "磁盘上仍在的旧版空缓存图片应自动重新入队复验"
        );
        assert!(
            !loaded.pending.contains_key(&key_of(&deleted_empty)),
            "磁盘上已不存在的图片不应重新入队"
        );
    }

    #[test]
    fn v1_failed_entries_requeue_once_on_upgrade_to_v2_while_keeping_ok_entries() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");

        let failed_img = dir.path().join("tall.png");
        let ok_img = dir.path().join("ok.png");
        let empty_ok_img = dir.path().join("empty_ok.png");
        std::fs::write(&failed_img, b"img").unwrap();
        std::fs::write(&ok_img, b"img").unwrap();
        std::fs::write(&empty_ok_img, b"img").unwrap();

        let v1_json = serde_json::json!({
            "cache_version": 1,
            "pending": {},
            "processed": {
                key_of(&failed_img): { "mtime": 100, "size": 3, "content": "", "outcome": "failed" },
                key_of(&ok_img): { "mtime": 200, "size": 3, "content": "正常文本", "outcome": "ok" },
                key_of(&empty_ok_img): { "mtime": 300, "size": 3, "content": "", "outcome": "ok" },
            }
        });
        std::fs::write(
            queue_path(&index_dir),
            serde_json::to_vec(&v1_json).unwrap(),
        )
        .unwrap();

        let loaded = load_state(&index_dir);
        assert_eq!(loaded.cache_version, OCR_CACHE_VERSION);
        assert!(loaded.pending.contains_key(&key_of(&failed_img)));
        assert!(!loaded.processed.contains_key(&key_of(&failed_img)));
        assert_eq!(loaded.processed[&key_of(&ok_img)].outcome, OcrOutcome::Ok);
        assert_eq!(
            loaded.processed[&key_of(&empty_ok_img)].outcome,
            OcrOutcome::Ok
        );
        assert!(!loaded.pending.contains_key(&key_of(&empty_ok_img)));

        let q = OcrQueue::for_index_dir(&index_dir);
        q.mark_failed(failed_img.clone(), 100, 3);
        assert!(q.is_failed(&failed_img, 100, 3));
        assert!(!q.is_failed(&failed_img, 101, 3));
        assert!(!q.is_failed(&ok_img, 200, 3));
    }
}
