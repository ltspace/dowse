use std::sync::{Mutex, MutexGuard};

use serde::Serialize;

/// 建索引流程当前处在哪个阶段。`Idle` 也是"没有在建索引"的常态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum IndexingPhase {
    #[default]
    Idle,
    /// 全量重建的文本阶段：总量未知（走到哪算哪），只有"已处理数 + 当前文件"。
    Text,
    /// OCR 回填阶段：总量已知（文本阶段结束那一刻的图片队列长度，期间如果
    /// 常驻监听又发现新图片会顺势抬高），可以算出真实的完成比例。
    Ocr,
}

/// 建索引进度的一份快照，直接序列化给前端。窗口每次呼出都可以主动拉一次
/// 这份快照（见 `commands::indexing_status`），不用只靠事件流——事件在窗口
/// 隐藏期间照样会发，但前端没监听、也没地方存，重新唤出时必须能补一次。
#[derive(Debug, Clone, Serialize, Default)]
pub struct IndexingSnapshot {
    pub phase: IndexingPhase,
    /// 文本构建阶段的细分环节：`"scanning"` / `"indexing"` / `"committing"` / `"merging"`；
    /// 空闲或 OCR 阶段为空串。
    pub text_stage: String,
    pub text_processed: usize,
    /// 文本阶段待处理文件总数；枚举完成进入 `"indexing"` 后有确定值，扫描阶段或
    /// 流式路径下为 `None`。
    pub text_total: Option<usize>,
    pub text_current_file: String,
    pub ocr_processed: usize,
    pub ocr_total: usize,
    /// 正在进行的目录同步，可以跟 OCR 同时存在。
    pub sync: Option<SyncSnapshot>,
}

/// 一个目录的同步进度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncSnapshot {
    pub root: String,
    /// 跟 `text_stage` 同一套取值。
    pub stage: &'static str,
    pub processed: usize,
    /// 扫描时还不知道总数。
    pub total: Option<usize>,
}

/// 进程内常驻的建索引进度状态。写端是 `commands::rebuild_index`（文本阶段）
/// 和 OCR worker 池的进度回调（`watcher.rs`，OCR 阶段）；读端是
/// `commands::indexing_status`（前端窗口每次呼出时拉一次）和事件推送
/// （两条写路径各自顺手 `app.emit` 一次，供窗口开着时的实时刷新）。
///
/// 同步进度单独存：上面两个阶段随时会整份重置快照，不能把它带走。
pub struct IndexingStatus(Mutex<IndexingSnapshot>, Mutex<Option<SyncSnapshot>>);

impl IndexingStatus {
    pub fn new() -> Self {
        Self(Mutex::new(IndexingSnapshot::default()), Mutex::new(None))
    }

    pub fn snapshot(&self) -> IndexingSnapshot {
        let mut snapshot = self
            .0
            .lock()
            .expect("indexing status mutex poisoned")
            .clone();
        snapshot.sync = self.sync().clone();
        snapshot
    }

    fn sync(&self) -> MutexGuard<'_, Option<SyncSnapshot>> {
        self.1.lock().expect("indexing status mutex poisoned")
    }

    pub fn set_sync(&self, sync: SyncSnapshot) {
        *self.sync() = Some(sync);
    }

    /// `root` 同步完了。两条监听车道可能各同步各的，别清掉另一条正在汇报的。
    pub fn end_sync(&self, root: &str) {
        self.sync().take_if(|sync| sync.root == root);
    }

    /// 全量重建开始：清空上一轮的状态，进入文本阶段（初始处于扫描环节）。
    pub fn begin_text(&self) {
        let mut guard = self.0.lock().expect("indexing status mutex poisoned");
        *guard = IndexingSnapshot {
            phase: IndexingPhase::Text,
            text_stage: "scanning".to_string(),
            ..Default::default()
        };
    }

    /// 文本阶段的一次进度汇报：细分阶段 + 累计处理数 + 可选总数 + 当前文件，节奏跟
    /// `dowse://rebuild-progress` 事件完全一致（同一处回调顺手更新两边）。
    pub fn set_text_progress(
        &self,
        stage: &str,
        processed: usize,
        total: Option<usize>,
        current_file: String,
    ) {
        let mut guard = self.0.lock().expect("indexing status mutex poisoned");
        guard.phase = IndexingPhase::Text;
        guard.text_stage = stage.to_string();
        guard.text_processed = processed;
        guard.text_total = total;
        guard.text_current_file = current_file;
    }

    /// 文本阶段结束、准备进入 OCR 阶段：`total` 是这一刻 OCR 队列里还有多少张
    /// 图片没处理。0 张的话没有 OCR 阶段可言，直接回到 idle。
    pub fn begin_ocr(&self, total: usize) {
        let mut guard = self.0.lock().expect("indexing status mutex poisoned");
        if total == 0 {
            *guard = IndexingSnapshot::default();
            return;
        }
        guard.phase = IndexingPhase::Ocr;
        guard.ocr_total = total;
        guard.ocr_processed = 0;
    }

    /// OCR worker 每 flush 一批就调一次：`pending` 是那一刻队列里还剩多少张。
    /// 剩 0 张直接回到 idle（前端据此让"图片识别"那行淡出）。
    ///
    /// 常驻监听期间可能在 OCR 阶段途中又发现新图片（`pending` 超过当初
    /// `begin_ocr` 记的 `ocr_total`）——这种情况下把 `ocr_total` 顺势抬高，
    /// 保证 `ocr_processed = ocr_total - pending` 不会算出负数。
    pub fn set_ocr_pending(&self, pending: usize) {
        let mut guard = self.0.lock().expect("indexing status mutex poisoned");
        if pending == 0 {
            *guard = IndexingSnapshot::default();
            return;
        }
        guard.phase = IndexingPhase::Ocr;
        if pending > guard.ocr_total {
            guard.ocr_total = pending;
        }
        guard.ocr_processed = guard.ocr_total.saturating_sub(pending);
    }

    /// 移除根、迁移存储或冷启动恢复监听后对齐磁盘 `OcrQueue::pending_len()`：
    /// - `pending == 0`：回到 `Idle`；
    /// - `pending > 0`：若当前不在 OCR 阶段、总数未初始化、或移除根后剩余排队数已小于旧总数，
    ///   重置 `ocr_total = pending` 并进入 `Ocr` 阶段，避免残留已删除根的旧分母或卡死在半截进度。
    pub fn sync_ocr_pending_from_queue(&self, pending: usize) {
        let mut guard = self.0.lock().expect("indexing status mutex poisoned");
        if pending == 0 {
            *guard = IndexingSnapshot::default();
            return;
        }
        if guard.phase != IndexingPhase::Ocr || guard.ocr_total == 0 || pending != guard.ocr_total {
            guard.phase = IndexingPhase::Ocr;
            guard.ocr_total = pending;
            guard.ocr_processed = 0;
        }
    }

    /// 重建失败等场景下强制回到 idle，不留半截进度。
    pub fn reset_idle(&self) {
        let mut guard = self.0.lock().expect("indexing status mutex poisoned");
        *guard = IndexingSnapshot::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_sync_survives_ocr_updates_and_ends_per_root() {
        let status = IndexingStatus::new();
        let sync = SyncSnapshot {
            root: "D:\\".into(),
            stage: "scanning",
            processed: 200,
            total: None,
        };
        status.set_sync(sync.clone());
        status.set_ocr_pending(3);
        status.set_ocr_pending(0);
        assert_eq!(status.snapshot().sync, Some(sync.clone()));

        status.end_sync("C:\\");
        assert_eq!(status.snapshot().sync, Some(sync));
        status.end_sync("D:\\");
        assert_eq!(status.snapshot().sync, None);
    }

    #[test]
    fn sync_ocr_pending_from_queue_transitions_between_ocr_and_idle() {
        let status = IndexingStatus::new();
        assert_eq!(status.snapshot().phase, IndexingPhase::Idle);

        // 冷启动发现磁盘仍有 24 张待识别图片 -> 进入 Ocr 阶段
        status.sync_ocr_pending_from_queue(24);
        let snap = status.snapshot();
        assert_eq!(snap.phase, IndexingPhase::Ocr);
        assert_eq!(snap.ocr_total, 24);
        assert_eq!(snap.ocr_processed, 0);

        // 移除某个多图根后剩余 5 张 -> 分母收敛到 5
        status.sync_ocr_pending_from_queue(5);
        let snap2 = status.snapshot();
        assert_eq!(snap2.phase, IndexingPhase::Ocr);
        assert_eq!(snap2.ocr_total, 5);
        assert_eq!(snap2.ocr_processed, 0);

        // 移除全部带图根或迁移到空白库（pending == 0） -> 立即回到 Idle
        status.sync_ocr_pending_from_queue(0);
        let snap3 = status.snapshot();
        assert_eq!(snap3.phase, IndexingPhase::Idle);
        assert_eq!(snap3.ocr_total, 0);
        assert_eq!(snap3.ocr_processed, 0);
    }
}
