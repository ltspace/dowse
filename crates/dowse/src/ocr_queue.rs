//! 图片的 OCR 待处理/已处理状态，随索引目录持久化在
//! `<index_dir>-ocr-queue.json`。[`OcrQueue`] 按索引目录在进程内单例复用
//! （[`OcrQueue::for_index_dir`]），供全量重建、启动对账、增量更新、OCR
//! worker 池共享同一份内存状态——各自独立开一份会导致后写的覆盖先写的进度。
//! 已处理的识别结果连同内容一起缓存，避免全量重建时把所有图片重新 OCR 一遍。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::path_map::PathMap;

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

/// 同一文件在相同 `(mtime, size)` 下允许的最大连续非正常在途崩溃次数：
/// 前 2 次硬崩溃（未走优雅取消也未完成落库）后，第 3 次准备出队时自动隔离为 `OcrOutcome::Failed`，
/// 彻底阻断引发原生 WIC/PDF 驱动段错误的毒丸文件自启死循环。
const MAX_OCR_CRASH_ATTEMPTS: u8 = 2;

/// 一条待处理记录：入队时的 `(mtime, size)` 与在途崩溃计数。worker 处理完之后拿当时的三元组去核对——
/// 如果文件在排队期间又变了，仍然按最新状态重新识别（见 `OcrQueue::enqueue` 的覆盖语义）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stat {
    mtime: i64,
    size: u64,
    /// 进程在 WinRT 解码/识别该文件途中非正常终止遗留的累计次数（优雅 `stop` 退回时不递增）。
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    in_flight_attempts: u8,
}

/// 内存中尚未最终提交到 Tantivy 的在途任务快照：
/// - `in_winrt == true`：worker 正处于底层 WinRT 解码/渲染/OCR 阶段，同步镜像到轻量级
///   `<stem>-ocr-inflight.json`（仅数条路径，~200B），一旦该调用期间发生进程硬崩，下次启动会精确对该项累加
///   `in_flight_attempts`（绝不误伤已完成 WinRT 识别、正在内存批次等待 commit 的相邻文件）；
/// - `in_winrt == false`：WinRT 识别已成功返回，结果暂存于 `SharedOcrBatch` 等待批量 commit，
///   此时从 `<stem>-ocr-inflight.json` 立即移除，`save()` 仍会把它一并写回磁盘 `pending` 防丢。
#[derive(Debug, Clone, Copy)]
struct InFlightEntry {
    stat: Stat,
    in_winrt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct InflightRecord {
    mtime: i64,
    size: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct InflightSidecar {
    #[serde(default)]
    entries: HashMap<String, InflightRecord>,
}

/// `OcrQueue::pop_next` 的出队结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PopOutcome {
    Job {
        path: PathBuf,
        mtime: i64,
        size: u64,
        prior_crashes: u8,
    },
    Quarantined {
        path: PathBuf,
    },
    Empty,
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
    pending: PathMap<Stat>,
    #[serde(default)]
    processed: PathMap<Processed>,
    #[serde(skip)]
    in_flight: PathMap<InFlightEntry>,
}

impl Default for QueueState {
    fn default() -> Self {
        Self {
            cache_version: OCR_CACHE_VERSION,
            pending: PathMap::default(),
            processed: PathMap::default(),
            in_flight: PathMap::default(),
        }
    }
}

#[derive(Serialize)]
struct DiskQueueState<'a> {
    cache_version: u32,
    pending: std::borrow::Cow<'a, PathMap<Stat>>,
    processed: &'a PathMap<Processed>,
}

fn serialize_queue_state(state: &QueueState) -> Result<Vec<u8>> {
    let pending_cow = if state.in_flight.is_empty() {
        std::borrow::Cow::Borrowed(&state.pending)
    } else {
        let mut merged = state.pending.clone();
        for (k, entry) in state.in_flight.iter() {
            if merged.same_file(Path::new(k)).is_empty() {
                merged.insert(
                    k.clone(),
                    Stat {
                        mtime: entry.stat.mtime,
                        size: entry.stat.size,
                        in_flight_attempts: entry.stat.in_flight_attempts,
                    },
                );
            }
        }
        std::borrow::Cow::Owned(merged)
    };
    let disk_view = DiskQueueState {
        cache_version: state.cache_version,
        pending: pending_cow,
        processed: &state.processed,
    };
    Ok(serde_json::to_vec(&disk_view)?)
}

fn key_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 单例注册表的查找 key：规范化掉 `\\?\`/`\\?\UNC\` 前缀并在 Windows 下统一转小写，
/// 让不同写法或大小写的同一个索引目录路径落到同一个单例上（见 `for_index_dir` 的不变量说明）。
fn registry_key(index_dir: &Path) -> PathBuf {
    PathBuf::from(crate::meta::normalize_local_storage_key(index_dir))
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
        let mut map = registry.lock().unwrap_or_else(|e| e.into_inner());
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
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
        }
    }

    /// `path` 所在的盘是否没连接（或者盘符被别的盘占了）。
    pub(crate) fn is_drive_missing(&self, path: &Path) -> bool {
        crate::drives::is_under_any(path, &crate::drives::unreachable_roots(&self.index_dir))
    }

    /// 这个版本的文件是否已在队列里有记录：等待中、识别中，或者已有结果（成功或失败）。
    ///
    /// 只按路径原文查，不遍历；返回 `false` 时调用方再走不区分写法的查法。
    pub(crate) fn has_record(&self, path: &Path, mtime: i64, size: u64) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = key_of(path);
        let same = |m: i64, s: u64| (m, s) == (mtime, size);
        state
            .pending
            .get(&key)
            .is_some_and(|p| same(p.mtime, p.size))
            || state
                .in_flight
                .get(&key)
                .is_some_and(|f| same(f.stat.mtime, f.stat.size))
            || state
                .processed
                .get(&key)
                .is_some_and(|p| same(p.mtime, p.size))
    }

    /// 若该路径在给定 (mtime,size) 下已经**成功**识别过，返回缓存的双形态 content，
    /// 免去重新 OCR——全量重建索引时最常走到这条路径。
    ///
    /// 上次出错记为 `OcrOutcome::Failed` 的条目**不会**命中缓存，保证文件恢复可读
    /// 或程序升级后重建/补扫能自动重试。
    pub(crate) fn cached_content(&self, path: &Path, mtime: i64, size: u64) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let exact = key_of(path);
        if let Some(p) = state.processed.get(&exact) {
            return (p.outcome == OcrOutcome::Ok && p.mtime == mtime && p.size == size)
                .then(|| p.content.clone());
        }
        state
            .processed
            .same_file(path)
            .first()
            .and_then(|key| state.processed.get(key))
            .filter(|p| p.outcome == OcrOutcome::Ok && p.mtime == mtime && p.size == size)
            .map(|p| p.content.clone())
    }

    /// 把一张图片放进待处理队列（worker 池后台消化）。已经在 pending 里的同路径
    /// 会被新的 (mtime,size) 覆盖——文件在排队等待期间又变了，以最新状态为准。
    /// 若该路径之前记过 `Failed`，一并清掉旧失败记录，等待本次重新识别覆盖。
    pub(crate) fn enqueue(&self, path: PathBuf, mtime: i64, size: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = key_of(&path);
        let winrt_before = count_active_winrt(&state);
        state
            .processed
            .remove_same_file(&path, |_, p| p.outcome == OcrOutcome::Failed);
        state.in_flight.remove_same_file(&path, |_, _| true);
        state.pending.remove_same_file(&path, |k, _| k != key);
        state.pending.insert(
            key,
            Stat {
                mtime,
                size,
                in_flight_attempts: 0,
            },
        );
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
    }

    /// 判断给定路径在相同 `(mtime, size)` 下是否已处于待处理或在途识别队列中。
    pub(crate) fn is_pending(&self, path: &Path, mtime: i64, size: u64) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let exact = key_of(path);
        if let Some(s) = state.pending.get(&exact) {
            return s.mtime == mtime && s.size == size;
        }
        if let Some(f) = state.in_flight.get(&exact) {
            return f.stat.mtime == mtime && f.stat.size == size;
        }
        let same = |s: &Stat| s.mtime == mtime && s.size == size;
        state
            .pending
            .same_file(path)
            .iter()
            .any(|key| state.pending.get(key).is_some_and(same))
            || state
                .in_flight
                .same_file(path)
                .iter()
                .any(|key| state.in_flight.get(key).is_some_and(|f| same(&f.stat)))
    }

    /// 判断给定路径在相同 `(mtime, size)` 下是否已记录为识别失败（避免 `reconcile`
    /// 每次启动都无限重排同一个损坏/不可读文件；文件变更或主动重建仍会重试）。
    pub(crate) fn is_failed(&self, path: &Path, mtime: i64, size: u64) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let exact = key_of(path);
        if let Some(p) = state.processed.get(&exact) {
            return p.outcome == OcrOutcome::Failed && p.mtime == mtime && p.size == size;
        }
        state.processed.same_file(path).iter().any(|key| {
            state.processed.get(key).is_some_and(|p| {
                p.outcome == OcrOutcome::Failed && p.mtime == mtime && p.size == size
            })
        })
    }

    /// 若给定路径当前还在 `pending` 或 `in_flight` 中，将其移除（大小写与 `\\?\` 无关）。
    pub(crate) fn cancel_pending(&self, path: &Path) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before_p = state.pending.len();
        let before_f = state.in_flight.len();
        let winrt_before = count_active_winrt(&state);
        state.pending.remove_same_file(path, |_, _| true);
        state.in_flight.remove_same_file(path, |_, _| true);
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
        state.pending.len() != before_p || state.in_flight.len() != before_f
    }

    /// 按目录前缀取消 `dir` 子树内所有仍在排队或在途的 `pending`/`in_flight` 项（保留 `processed` 已识别缓存）。
    pub fn cancel_pending_prefix(&self, dir: &Path) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before_p = state.pending.len();
        let before_f = state.in_flight.len();
        let winrt_before = count_active_winrt(&state);
        state.pending.remove_inside(dir);
        state.in_flight.remove_inside(dir);
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
        state.pending.len() != before_p || state.in_flight.len() != before_f
    }

    /// 彻底移除单个路径在 `pending`、`in_flight` 与 `processed` 中的所有条目（文件删除时同步回收缓存，大小写与 `\\?\` 无关）。
    pub fn remove_path(&self, path: &Path) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before_p = state.pending.len();
        let before_f = state.in_flight.len();
        let before_c = state.processed.len();
        let winrt_before = count_active_winrt(&state);
        state.pending.remove_same_file(path, |_, _| true);
        state.in_flight.remove_same_file(path, |_, _| true);
        state.processed.remove_same_file(path, |_, _| true);
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
        state.pending.len() != before_p
            || state.in_flight.len() != before_f
            || state.processed.len() != before_c
    }

    /// 按目录前缀彻底移除 `dir` 子树在 `pending`、`in_flight` 与 `processed` 中的所有条目（目录删除时同步回收缓存，大小写与 `\\?\` 无关）。
    pub fn remove_prefix(&self, dir: &Path) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before_p = state.pending.len();
        let before_f = state.in_flight.len();
        let before_c = state.processed.len();
        let winrt_before = count_active_winrt(&state);
        state.pending.remove_inside(dir);
        state.in_flight.remove_inside(dir);
        state.processed.remove_inside(dir);
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
        state.pending.len() != before_p
            || state.in_flight.len() != before_f
            || state.processed.len() != before_c
    }

    /// worker 取下一项待处理任务并将其移入内存 `in_flight` 表：
    /// - 在最终 `mark_processed` / `mark_failed` 前，任何 `save()` 调用都会把 `in_flight`
    ///   一并持久化回磁盘 JSON 的 `pending` 列表，消除 USN 快车道提前出队造成的永久丢任务；
    /// - 若该文件此前已连续 `>= MAX_OCR_CRASH_ATTEMPTS` 次在识别途中触发进程硬崩溃，
    ///   自动隔离标记为 `OcrOutcome::Failed` 并落盘跳过，阻断毒丸崩溃自启死循环。
    pub(crate) fn pop_next(&self) -> PopOutcome {
        let outcome = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(key) = state.pending.keys().next().cloned() else {
                return PopOutcome::Empty;
            };
            let Some(stat) = state.pending.remove(&key) else {
                return PopOutcome::Empty;
            };
            let path = PathBuf::from(&key);
            if stat.in_flight_attempts >= MAX_OCR_CRASH_ATTEMPTS {
                let winrt_before = count_active_winrt(&state);
                state.in_flight.remove_same_file(&path, |_, _| true);
                state.processed.remove_same_file(&path, |k, _| k != key);
                state.processed.insert(
                    key,
                    Processed {
                        mtime: stat.mtime,
                        size: stat.size,
                        content: String::new(),
                        outcome: OcrOutcome::Failed,
                    },
                );
                if count_active_winrt(&state) != winrt_before {
                    sync_inflight_sidecar(&self.index_dir, &state);
                }
                PopOutcome::Quarantined { path }
            } else {
                state.in_flight.remove_same_file(&path, |k, _| k != key);
                state.in_flight.insert(
                    key,
                    InFlightEntry {
                        stat,
                        in_winrt: true,
                    },
                );
                sync_inflight_sidecar(&self.index_dir, &state);
                PopOutcome::Job {
                    path,
                    mtime: stat.mtime,
                    size: stat.size,
                    prior_crashes: stat.in_flight_attempts,
                }
            }
        };
        if matches!(outcome, PopOutcome::Quarantined { .. }) {
            let _ = self.save();
        }
        outcome
    }

    /// worker 取一项待处理（遇到已达崩溃阈值的毒丸项时自动隔离跳过并继续取下一项）。
    #[cfg(test)]
    pub(crate) fn pop_pending(&self) -> Option<(PathBuf, i64, u64)> {
        loop {
            match self.pop_next() {
                PopOutcome::Job {
                    path, mtime, size, ..
                } => return Some((path, mtime, size)),
                PopOutcome::Quarantined { path } => {
                    crate::diag::log_warn(
                        "ocr",
                        tr!(
                            "检测到文件连续 {} 次在 OCR 识别途中非正常中断，自动隔离标记为失败: {}",
                            MAX_OCR_CRASH_ATTEMPTS,
                            crate::display_path(&path.to_string_lossy())
                        ),
                    );
                }
                PopOutcome::Empty => return None,
            }
        }
    }

    /// 标记在途任务已安全完成 WinRT 解码/识别，正在内存批次中等待 Tantivy 提交：
    /// 立即将其从 `<stem>-ocr-inflight.json` 移除，后续落盘仍将其写回 `pending` 防丢，但绝不误累加崩溃计数。
    pub(crate) fn finish_winrt_stage(&self, path: &Path, mtime: i64, size: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for key in state.in_flight.same_file(path) {
            if let Some(entry) = state.in_flight.get_mut(&key)
                && entry.in_winrt
                && entry.stat.mtime == mtime
                && entry.stat.size == size
            {
                entry.in_winrt = false;
                changed = true;
            }
        }
        if changed {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
    }

    /// 丢弃不再需要写回或重排的在途占位记录（如云端占位跳过、或写回前文件已被删除/覆盖）。
    pub(crate) fn discard_in_flight(&self, path: &Path, mtime: i64, size: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let winrt_before = count_active_winrt(&state);
        state.in_flight.remove_same_file(path, |_, entry| {
            entry.stat.mtime == mtime && entry.stat.size == size
        });
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
    }

    /// 因优雅停止（`OcrPipeline::stop` 取消）或瞬时写索引失败将在途任务原样退回 `pending`：
    /// 保留原有 `in_flight_attempts`（**不**递增崩溃计数），且不覆盖排队期间新入队的更新版本。
    pub(crate) fn requeue_cancelled(&self, path: PathBuf, mtime: i64, size: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let winrt_before = count_active_winrt(&state);
        let mut prior_crashes = 0u8;
        state.in_flight.remove_same_file(&path, |_, entry| {
            let matched = entry.stat.mtime == mtime && entry.stat.size == size;
            if matched {
                prior_crashes = entry.stat.in_flight_attempts;
            }
            matched
        });
        if state.pending.same_file(&path).is_empty() {
            state.pending.insert(
                key_of(&path),
                Stat {
                    mtime,
                    size,
                    in_flight_attempts: prior_crashes,
                },
            );
        }
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
    }

    /// 待处理项数，给 CLI 的 drain_ocr_queue 判断"清空了没"用。
    pub fn pending_len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .len()
    }

    /// worker **成功**识别完一张图片并落进 Tantivy 后回填：清理同版本在途记录并写进 `processed` 缓存
    /// （空字符串代表"识别成功但确实无文字"，同样不再重复 OCR）。
    pub(crate) fn mark_processed(&self, path: PathBuf, mtime: i64, size: u64, content: String) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let winrt_before = count_active_winrt(&state);
        let key = key_of(&path);
        state.in_flight.remove_same_file(&path, |_, entry| {
            entry.stat.mtime == mtime && entry.stat.size == size
        });
        state.processed.remove_same_file(&path, |k, _| k != key);
        state.processed.insert(
            key,
            Processed {
                mtime,
                size,
                content,
                outcome: OcrOutcome::Ok,
            },
        );
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
    }

    /// worker 打开/解码/识别出错时记录失败态：不会立即重新入队（防损坏图片死循环），
    /// 但 `cached_content` 不会命中它，下次重建或重新补扫会自动重试（Issue #72）。
    pub(crate) fn mark_failed(&self, path: PathBuf, mtime: i64, size: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let winrt_before = count_active_winrt(&state);
        let key = key_of(&path);
        state.in_flight.remove_same_file(&path, |_, entry| {
            entry.stat.mtime == mtime && entry.stat.size == size
        });
        let has_newer_pending = state.pending.same_file(&path).iter().any(|k| {
            state
                .pending
                .get(k)
                .is_some_and(|s| s.mtime != mtime || s.size != size)
        });
        if !has_newer_pending {
            state.processed.remove_same_file(&path, |k, _| k != key);
            state.processed.insert(
                key,
                Processed {
                    mtime,
                    size,
                    content: String::new(),
                    outcome: OcrOutcome::Failed,
                },
            );
        }
        if count_active_winrt(&state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, &state);
        }
    }

    /// 原子落盘 OCR 队列状态（未完成落库的 `in_flight` 条目会一并写回磁盘 `pending`，避免异常中断丢失）。
    pub fn save(&self) -> Result<()> {
        let bytes = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            sync_inflight_sidecar(&self.index_dir, &state);
            serialize_queue_state(&state)?
        };
        let path = queue_path(&self.index_dir);
        crate::meta::atomic_write_file(&path, &bytes)
            .context(crate::i18n::tr_str("写 OCR 队列状态失败"))
    }

    /// 根目录换了路径（盘符变了）：把名下的条目改到新路径，识别结果照常可用。只改内存。
    pub(crate) fn move_roots(&self, moves: &[crate::drives::RootMove]) {
        if moves.is_empty() {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = &mut *guard;
        let rebased = |key: String| {
            crate::drives::rebase(Path::new(&key), moves).map_or(key, |path| key_of(&path))
        };
        let winrt_before = count_active_winrt(state);
        // 正在识别的文件用的是旧路径，结果对不上号了，按新路径重新排队。
        let in_flight = std::mem::take(&mut state.in_flight);
        for (key, entry) in in_flight {
            match crate::drives::rebase(Path::new(&key), moves) {
                Some(_) => {
                    state.pending.insert_if_missing(key, entry.stat);
                }
                None => {
                    state.in_flight.insert(key, entry);
                }
            }
        }
        state.pending = std::mem::take(&mut state.pending)
            .into_iter()
            .map(|(key, stat)| (rebased(key), stat))
            .collect();
        state.processed = std::mem::take(&mut state.processed)
            .into_iter()
            .map(|(key, done)| (rebased(key), done))
            .collect();
        if count_active_winrt(state) != winrt_before {
            sync_inflight_sidecar(&self.index_dir, state);
        }
    }

    /// 按当前已注册根目录裁剪队列：
    /// - 不落在任何已注册根之下的条目一律淘汰；
    /// - 所属注册根当前离线（外接盘未挂载）的条目**完整保留**（跳过逐文件磁盘探测，保护昂贵 OCR 缓存）；
    /// - 所属注册根在线但文件已从磁盘删除的条目予以淘汰。
    pub fn compact(&self, roots: &[PathBuf]) {
        if roots.is_empty() {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let winrt_before = count_active_winrt(&state);
            state.pending.clear();
            state.in_flight.clear();
            state.processed.clear();
            if winrt_before > 0 {
                sync_inflight_sidecar(&self.index_dir, &state);
            }
            return;
        }

        let unreachable = crate::drives::unreachable_roots(&self.index_dir);
        let root_online: Vec<(&Path, bool)> = roots
            .iter()
            .map(|r| {
                let online = !crate::drives::matches_any_root(r, &unreachable)
                    && crate::cloud::path_exists_no_follow(r);
                (r.as_path(), online)
            })
            .collect();

        let (mut to_evict, to_stat) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut evict = HashSet::new();
            let mut need_stat = HashSet::new();
            for key in state
                .pending
                .keys()
                .chain(state.in_flight.keys())
                .chain(state.processed.keys())
            {
                let path = Path::new(key);
                match root_online
                    .iter()
                    .find(|(r, _)| crate::meta::path_is_same_or_inside(path, r))
                {
                    None => {
                        evict.insert(key.clone());
                    }
                    Some((_, false)) => {
                        // 所属注册根当前离线不可达：保留该缓存，不触发逐文件 stat。
                    }
                    Some((_, true)) => {
                        need_stat.insert(key.clone());
                    }
                }
            }
            (evict, need_stat)
        };

        // 在锁外执行在线根的磁盘存在性探测，避免大量 Win32 文件属性查询阻塞并发读取。
        for key in to_stat {
            if !crate::cloud::path_exists_no_follow(Path::new(&key)) {
                to_evict.insert(key);
            }
        }

        if !to_evict.is_empty() {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let winrt_before = count_active_winrt(&state);
            state.pending.retain(|key, _| !to_evict.contains(key));
            state.in_flight.retain(|key, _| !to_evict.contains(key));
            state.processed.retain(|key, _| !to_evict.contains(key));
            if count_active_winrt(&state) != winrt_before {
                sync_inflight_sidecar(&self.index_dir, &state);
            }
        }
    }
}

fn queue_path(index_dir: &Path) -> PathBuf {
    crate::storage::ocr_queue_sibling_path(index_dir)
}

fn inflight_path(index_dir: &Path) -> PathBuf {
    crate::storage::ocr_inflight_sibling_path(index_dir)
}

fn count_active_winrt(state: &QueueState) -> usize {
    state.in_flight.values().filter(|e| e.in_winrt).count()
}

fn sync_inflight_sidecar(index_dir: &Path, state: &QueueState) {
    let sidecar_path = inflight_path(index_dir);
    let entries: HashMap<String, InflightRecord> = state
        .in_flight
        .iter()
        .filter(|(_, entry)| entry.in_winrt)
        .map(|(k, entry)| {
            (
                k.clone(),
                InflightRecord {
                    mtime: entry.stat.mtime,
                    size: entry.stat.size,
                },
            )
        })
        .collect();
    if entries.is_empty() {
        let _ = std::fs::remove_file(&sidecar_path);
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(&InflightSidecar { entries })
        // 每张图片写两次，而且握着全部 worker 共用的锁：等磁盘会让整个池子排队。这份账本只防
        // 进程崩溃，不必落盘。
        && let Err(err) = crate::meta::atomic_write_file_unsynced(&sidecar_path, &bytes)
    {
        crate::diag::log_warn(
            "ocr",
            tr!(
                "写入 OCR 在途崩溃账本失败 {}: {err}",
                crate::display_path(&sidecar_path.to_string_lossy())
            ),
        );
    }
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
                            in_flight_attempts: 0,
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
                            in_flight_attempts: 0,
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
        state.pending.insert_if_missing(key, stat);
    }
    state.cache_version = OCR_CACHE_VERSION;
}

/// 读取失败（文件不存在/损坏）一律按空队列处理，不往外传错误——OCR 队列状态
/// 只是个"能省则省"的进度缓存，丢了大不了重新识别一遍，不该拖累索引整体可用性。
fn load_state(index_dir: &Path) -> QueueState {
    let path = queue_path(index_dir);
    let mut state = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<QueueState>(&bytes) {
            Ok(mut state) => {
                migrate_legacy_state(&mut state);
                state
            }
            Err(err) => {
                crate::diag::log_warn(
                    "ocr",
                    tr!(
                        "OCR 队列状态解析失败，按空队列处理 {}: {err}",
                        crate::display_path(&path.to_string_lossy())
                    ),
                );
                QueueState::default()
            }
        },
        Err(_) => QueueState::default(),
    };

    // 吸收上次进程在 WinRT 解码/识别途中硬崩溃遗留的 `<stem>-ocr-inflight.json` 账本：
    // 仅对崩溃瞬间真正处于 `in_winrt == true` 的条目递增 `in_flight_attempts`，
    // 并先将更新后的崩溃计数原子写回 `<stem>-ocr-queue.json`，再移除 sidecar。
    let sidecar_path = inflight_path(index_dir);
    if let Ok(sidecar_bytes) = std::fs::read(&sidecar_path) {
        let mut mutated = false;
        if let Ok(sidecar) = serde_json::from_slice::<InflightSidecar>(&sidecar_bytes) {
            for (crash_key, rec) in sidecar.entries {
                let crash_path = Path::new(&crash_key);
                let already_processed = state.processed.same_file(crash_path).iter().any(|k| {
                    state
                        .processed
                        .get(k)
                        .is_some_and(|p| p.mtime == rec.mtime && p.size == rec.size)
                });
                if already_processed {
                    continue;
                }
                if let Some(stat) = state.pending.get_mut(&crash_key) {
                    if stat.mtime == rec.mtime && stat.size == rec.size {
                        stat.in_flight_attempts = stat.in_flight_attempts.saturating_add(1);
                        mutated = true;
                    }
                    continue;
                }
                if let Some(key) = state.pending.same_file(crash_path).first()
                    && let Some(stat) = state.pending.get_mut(key)
                {
                    if stat.mtime == rec.mtime && stat.size == rec.size {
                        stat.in_flight_attempts = stat.in_flight_attempts.saturating_add(1);
                        mutated = true;
                    }
                    continue;
                }
                if crate::cloud::path_exists_no_follow(crash_path) {
                    state.pending.insert(
                        crash_key,
                        Stat {
                            mtime: rec.mtime,
                            size: rec.size,
                            in_flight_attempts: 1,
                        },
                    );
                    mutated = true;
                }
            }
        }
        if mutated
            && let Ok(bytes) = serialize_queue_state(&state)
            && crate::meta::atomic_write_file(&path, &bytes).is_ok()
        {
            let _ = std::fs::remove_file(&sidecar_path);
        } else if !mutated {
            let _ = std::fs::remove_file(&sidecar_path);
        }
    }

    state
}

#[cfg(test)]
fn save_state(index_dir: &Path, state: &QueueState) -> Result<()> {
    let path = queue_path(index_dir);
    let bytes = serialize_queue_state(state)?;
    crate::meta::atomic_write_file(&path, &bytes)
        .context(crate::i18n::tr_str("写 OCR 队列状态失败"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load_state_round_trips_pending_and_processed() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");

        let mut state = QueueState::default();
        state.pending.insert(
            "C:\\shots\\a.png".to_string(),
            Stat {
                mtime: 1,
                size: 2,
                in_flight_attempts: 0,
            },
        );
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

    #[test]
    fn compact_preserves_offline_registered_root_cache_and_singleton_folds_case() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("IndexDir");
        if cfg!(windows) {
            let lower = dir.path().join("indexdir");
            let a = OcrQueue::for_index_dir(&index_dir);
            let b = OcrQueue::for_index_dir(&lower);
            assert!(
                Arc::ptr_eq(&a, &b),
                "Windows 下不同大小写的 index_dir 必须命中同一个 OcrQueue 单例"
            );
        }

        let online_root = dir.path().join("online_root");
        std::fs::create_dir_all(&online_root).unwrap();
        let online_kept = online_root.join("kept.png");
        let online_deleted = online_root.join("deleted.png");
        std::fs::write(&online_kept, b"img").unwrap();
        std::fs::write(&online_deleted, b"img").unwrap();

        // 模拟当前已拔出的外接盘注册根（目录在磁盘不存在，但仍在 registered_roots 中）。
        let offline_root = dir.path().join("offline_external_drive_root");
        let offline_img = offline_root.join("trip_photo.png");
        let unregistered_img = dir.path().join("unregistered").join("orphan.png");

        let queue = OcrQueue::for_index_dir(&index_dir);
        queue.mark_processed(online_kept.clone(), 1, 3, "在线保留".to_string());
        queue.mark_processed(online_deleted.clone(), 1, 3, "在线已删".to_string());
        queue.mark_processed(offline_img.clone(), 2, 5, "离线盘宝贵缓存".to_string());
        queue.mark_processed(unregistered_img.clone(), 3, 7, "未注册根缓存".to_string());

        std::fs::remove_file(&online_deleted).unwrap();
        queue.compact(&[online_root.clone(), offline_root.clone()]);

        assert_eq!(
            queue.cached_content(&online_kept, 1, 3).as_deref(),
            Some("在线保留")
        );
        assert!(
            queue.cached_content(&online_deleted, 1, 3).is_none(),
            "在线根下已删除文件的缓存应被淘汰"
        );
        assert_eq!(
            queue.cached_content(&offline_img, 2, 5).as_deref(),
            Some("离线盘宝贵缓存"),
            "离线已注册根下的 OCR 缓存必须完整保留"
        );
        assert!(
            queue.cached_content(&unregistered_img, 3, 7).is_none(),
            "不属于任何已注册根的缓存应被淘汰"
        );

        // remove_path / remove_prefix / cancel_pending_prefix 回归验证
        let sub_dir = online_root.join("SubAlbum");
        let sub_img = sub_dir.join("pic.png");
        queue.enqueue(sub_img.clone(), 10, 20);
        queue.mark_processed(sub_img.clone(), 10, 20, "相册文字".to_string());
        assert!(queue.cancel_pending_prefix(&sub_dir));
        assert_eq!(queue.pending_len(), 0);
        assert!(
            queue.cached_content(&sub_img, 10, 20).is_some(),
            "cancel_pending_prefix 只取消待处理项，不删已识别缓存"
        );
        assert!(queue.remove_prefix(&sub_dir));
        assert!(
            queue.cached_content(&sub_img, 10, 20).is_none(),
            "remove_prefix 应彻底清理子树缓存"
        );
        assert!(queue.remove_path(&online_kept));
        assert!(queue.cached_content(&online_kept, 1, 3).is_none());
    }

    #[test]
    fn in_flight_items_persist_across_save_and_poison_pills_quarantine_without_false_positive_on_stop()
     {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let poison = dir.path().join("poison.png");
        let healthy = dir.path().join("healthy.png");

        // 第 1 轮：pop_next 取出 poison 与 healthy，poison 处于 WinRT 途中发生硬崩溃（未 mark_processed/requeue），
        // healthy 则是收到优雅 stop 调用了 requeue_cancelled。
        {
            let q1 = OcrQueue::for_index_dir(&index_dir);
            q1.enqueue(poison.clone(), 10, 100);
            q1.enqueue(healthy.clone(), 20, 200);
            assert!(q1.is_pending(&poison, 10, 100));

            let mut popped = Vec::new();
            while let PopOutcome::Job {
                path,
                mtime,
                size,
                prior_crashes,
            } = q1.pop_next()
            {
                assert_eq!(prior_crashes, 0);
                // 出队在途期间 is_pending 仍应返回 true，防止 reconcile 重复入队
                assert!(q1.is_pending(&path, mtime, size));
                popped.push((path, mtime, size));
            }
            assert_eq!(popped.len(), 2);
            for (path, mtime, size) in popped {
                if path == healthy {
                    q1.requeue_cancelled(path, mtime, size);
                }
            }
            // 落盘：在途未完成的 poison 也必须写回磁盘 pending（避免 USN 快车道永久丢任务），且记 1 次在途中断；
            // 优雅取消退回的 healthy 则保持 in_flight_attempts == 0。
            q1.save().unwrap();
        }
        OcrQueue::evict(&index_dir);

        // 第 2 轮重启：poison 已累计 1 次硬崩（仍允许再试 1 次），healthy 为 0 次。
        {
            let loaded1 = load_state(&index_dir);
            assert_eq!(
                loaded1.pending.len(),
                2,
                "在途未落库任务必须在磁盘 JSON pending 中完整保留"
            );
            assert_eq!(loaded1.pending[&key_of(&poison)].in_flight_attempts, 1);
            assert_eq!(loaded1.pending[&key_of(&healthy)].in_flight_attempts, 0);

            let q2 = OcrQueue::for_index_dir(&index_dir);
            // 模拟 poison 第 2 次进入 WinRT 再次硬崩溃，healthy 再次被优雅 stop 取消
            let mut popped2 = Vec::new();
            while let PopOutcome::Job {
                path,
                mtime,
                size,
                prior_crashes,
            } = q2.pop_next()
            {
                popped2.push((path, mtime, size, prior_crashes));
            }
            let mut saw_poison = false;
            for (path, mtime, size, prior_crashes) in popped2 {
                if path == poison {
                    assert_eq!(prior_crashes, 1);
                    saw_poison = true;
                } else if path == healthy {
                    assert_eq!(prior_crashes, 0);
                    q2.requeue_cancelled(path, mtime, size);
                }
            }
            assert!(saw_poison);
            q2.save().unwrap();
        }
        OcrQueue::evict(&index_dir);

        // 第 3 轮重启：poison 已连续 2 次硬崩溃达到阈值，出队时必须直接自动隔离为 Failed，不再进入 WinRT；
        // 而经历了 2 次正常优雅退出的 healthy 毫发无损正常出队处理！
        {
            let q3 = OcrQueue::for_index_dir(&index_dir);
            let mut jobs = Vec::new();
            let mut quarantined = Vec::new();
            loop {
                match q3.pop_next() {
                    PopOutcome::Job {
                        path,
                        mtime,
                        size,
                        prior_crashes,
                    } => {
                        jobs.push((path.clone(), prior_crashes));
                        q3.mark_processed(path, mtime, size, "healthy_text".to_string());
                    }
                    PopOutcome::Quarantined { path } => quarantined.push(path),
                    PopOutcome::Empty => break,
                }
            }
            assert_eq!(
                quarantined,
                vec![poison.clone()],
                "毒丸文件必须在第 3 次尝试前自动熔断隔离"
            );
            assert_eq!(
                jobs,
                vec![(healthy.clone(), 0)],
                "优雅重启过的文件不得被误杀"
            );
            assert!(
                q3.is_failed(&poison, 10, 100),
                "毒丸文件必须落盘为 Failed 状态"
            );
            assert_eq!(
                q3.cached_content(&healthy, 20, 200).as_deref(),
                Some("healthy_text")
            );
        }
    }

    #[test]
    fn multi_worker_rapid_good_then_poison_crash_never_misattributes_to_good_file() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let good = dir.path().join("good.png");
        let poison = dir.path().join("poison.png");
        std::fs::write(&good, b"good").unwrap();
        std::fs::write(&poison, b"poison").unwrap();

        // 初始入队落盘（模拟 rebuild_index / reconcile 已保存初始 pending）
        {
            let q0 = OcrQueue::for_index_dir(&index_dir);
            q0.enqueue(good.clone(), 100, 4);
            q0.enqueue(poison.clone(), 200, 6);
            q0.save().unwrap();
        }
        OcrQueue::evict(&index_dir);

        // 连续模拟 2 次多 worker 毫秒级并发：
        // Worker 1 取出 good.png 并迅速完成 WinRT 阶段（finish_winrt_stage，尚在内存批次等待 commit，未调 queue.save()）；
        // <1ms 后 Worker 2 取出 poison.png 进入 WinRT 并立即触发原生段错误硬崩（同样未调 queue.save()）。
        for expected_prior in [0u8, 1u8] {
            let q = OcrQueue::for_index_dir(&index_dir);
            let mut saw_good = false;
            let mut saw_poison = false;
            while let PopOutcome::Job {
                path,
                mtime,
                size,
                prior_crashes,
            } = q.pop_next()
            {
                if path == good {
                    assert_eq!(
                        prior_crashes, 0,
                        "已完成 WinRT 阶段的正常图片绝不能被栽赃累加崩溃计数"
                    );
                    q.finish_winrt_stage(&path, mtime, size);
                    saw_good = true;
                } else if path == poison {
                    assert_eq!(prior_crashes, expected_prior);
                    saw_poison = true;
                }
            }
            assert!(saw_good && saw_poison);
            // 注意：此处故意不调用 q.save()，直接模拟进程在 poison.png 的 WinRT 调用中瞬间硬崩溃！
            OcrQueue::evict(&index_dir);
        }

        // 第 3 次重启：poison.png 必须已累计 2 次硬崩溃并自动熔断隔离为 Failed；
        // good.png 必须保持 prior_crashes == 0 正常出队完成处理！
        let q_final = OcrQueue::for_index_dir(&index_dir);
        let mut jobs = Vec::new();
        let mut quarantined = Vec::new();
        loop {
            match q_final.pop_next() {
                PopOutcome::Job {
                    path,
                    mtime,
                    size,
                    prior_crashes,
                } => {
                    jobs.push((path.clone(), prior_crashes));
                    q_final.finish_winrt_stage(&path, mtime, size);
                    q_final.mark_processed(path, mtime, size, "good_ocr".to_string());
                }
                PopOutcome::Quarantined { path } => quarantined.push(path),
                PopOutcome::Empty => break,
            }
        }
        q_final.save().unwrap();

        assert_eq!(quarantined, vec![poison.clone()]);
        assert_eq!(jobs, vec![(good.clone(), 0)]);
        assert!(q_final.is_failed(&poison, 200, 6));
        assert_eq!(
            q_final.cached_content(&good, 100, 4).as_deref(),
            Some("good_ocr")
        );
        assert!(
            !inflight_path(&index_dir).exists(),
            "全部 WinRT 在途任务结束后不应残留 -ocr-inflight.json"
        );
    }

    #[cfg(windows)]
    #[test]
    fn short_8dot3_and_canonical_paths_deduplicate_in_ocr_queue() {
        let short_root = Path::new(r"C:\PROGRA~1");
        if !short_root.exists() {
            return;
        }
        let expanded = short_root
            .canonicalize()
            .expect("C:\\PROGRA~1 exists so canonicalize must succeed");
        let short_file = short_root.join(r"Common Files\dowse-8dot3-probe.png");
        let long_file = expanded.join(r"Common Files\dowse-8dot3-probe.png");

        assert!(crate::meta::path_is_same(&short_file, &long_file));
        assert_eq!(
            crate::meta::normalize_local_storage_key(&short_file),
            crate::meta::normalize_local_storage_key(&long_file)
        );

        let sandbox = tempfile::tempdir().unwrap();
        let index_dir = sandbox.path().join("index");
        let queue = OcrQueue::for_index_dir(&index_dir);
        // 模拟 legacy 迁移按短路径入队后，rebuild_index 又按 canonicalize 长路径入队：
        // pending 必须去重为 1 条，避免 drain_ocr_queue 对同一文件重复识别两次。
        queue.enqueue(short_file.clone(), 111, 222);
        queue.enqueue(long_file.clone(), 111, 222);
        assert_eq!(queue.pending_len(), 1);
        assert!(queue.is_pending(&short_file, 111, 222));
        assert!(queue.is_pending(&long_file, 111, 222));

        let PopOutcome::Job {
            path, mtime, size, ..
        } = queue.pop_next()
        else {
            panic!("expected single deduplicated OCR job");
        };
        assert_eq!(queue.pending_len(), 0);
        queue.finish_winrt_stage(&path, mtime, size);
        queue.mark_processed(path, mtime, size, "probe_ocr".to_string());
        assert_eq!(
            queue.cached_content(&short_file, 111, 222).as_deref(),
            Some("probe_ocr")
        );
        OcrQueue::evict(&index_dir);
    }
}
