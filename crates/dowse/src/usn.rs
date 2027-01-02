//! USN 事件源：运行期文件监听从 notify 换成读 USN Journal（设计文档第三节），
//! 外加游标补账（第四节）。只在 Windows 上编译（`mod usn;` 本身已经
//! `#[cfg(windows)]` 限定，理由同 mft.rs，这里不重复标注）。

use std::collections::{HashMap, HashSet};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_NAME_NORMALIZED,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType, GetFinalPathNameByHandleW,
    OpenFileById,
};
use windows::Win32::System::IO::{CancelSynchronousIo, DeviceIoControl};
use windows::Win32::System::Ioctl::{
    CREATE_USN_JOURNAL_DATA, FSCTL_CREATE_USN_JOURNAL, FSCTL_QUERY_USN_JOURNAL,
    FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
};

use crate::cursor::{CursorSync, UsnCursor, VolumeKey};
use crate::events::{Debouncer, WatchEvent};
use crate::frn_table::{FrnEntry, FrnTable};
use crate::indexer::IndexProgress;
use crate::updater::IndexUpdater;
use crate::usn_translate::{UsnOutcome, UsnRecord, UsnTranslator, parse_usn_record_v2_bytes};
use crate::volume;
use crate::watch::WatchProgress;
use crate::watch::{EventSource, WatchGuard};

/// FSCTL_READ_USN_JOURNAL 单次调用的输出缓冲大小，跟 mft.rs 的 MFT 枚举缓冲
/// 同一个量级——够装几百条记录，调用次数和内存占用的平衡点。
const READ_BUFFER_SIZE: usize = 64 * 1024;
/// 新建 Journal（这个卷之前从没建过）时的初始大小/扩容步长。多数机器上卷早就
/// 有 Journal 在跑（Windows 索引服务/杀软都会用到），这两个值只在从没建过时
/// 生效，不追求精确，够用就行。
const DEFAULT_JOURNAL_MAX_SIZE: u64 = 32 * 1024 * 1024;
const DEFAULT_JOURNAL_ALLOCATION_DELTA: u64 = 4 * 1024 * 1024;
/// 实时监听时 FSCTL_READ_USN_JOURNAL 隔多久（秒）看一次有没有新记录。到点没有记录
/// 它并不返回，而是接着等下一轮，所以停止时要靠 [`join_cancelling_io`] 打断。
const LIVE_READ_TIMEOUT_SECS: u64 = 1;
const CANCEL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

/// Win32 HANDLE 本质是进程句柄表里的一个不透明整数，不是需要 Rust 借用检查器
/// 关心的真实内存指针——跨线程传递、从另一个线程发起 Win32 调用是微软自己
/// 文档化支持的用法。windows crate 没有默认让 HANDLE 实现 Send（它的定义只是
/// 包了一个裸指针），这里手动补上。
struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}

/// 查询一个已打开的卷句柄对应的 Journal 状态；这个卷还没建过 Journal
/// （ERROR_JOURNAL_NOT_ACTIVE）就先建一个再查一次。
fn query_or_create_journal(handle: HANDLE) -> Result<USN_JOURNAL_DATA_V0> {
    match query_journal(handle) {
        Ok(data) => Ok(data),
        Err(err) if is_journal_not_active(&err) => {
            create_journal(handle).context(crate::i18n::tr_str("创建 USN Journal 失败"))?;
            query_journal(handle).context(crate::i18n::tr_str("查询 USN Journal 失败"))
        }
        Err(err) => Err(err).context(crate::i18n::tr_str("查询 USN Journal 失败")),
    }
}

fn is_journal_not_active(err: &windows::core::Error) -> bool {
    err.code() == windows::Win32::Foundation::ERROR_JOURNAL_NOT_ACTIVE.to_hresult()
}

fn query_journal(handle: HANDLE) -> windows::core::Result<USN_JOURNAL_DATA_V0> {
    let mut data = USN_JOURNAL_DATA_V0::default();
    let mut bytes_returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some(std::ptr::from_mut(&mut data).cast::<core::ffi::c_void>()),
            std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut bytes_returned),
            None,
        )
    }?;
    Ok(data)
}

fn create_journal(handle: HANDLE) -> windows::core::Result<()> {
    let input = CREATE_USN_JOURNAL_DATA {
        MaximumSize: DEFAULT_JOURNAL_MAX_SIZE,
        AllocationDelta: DEFAULT_JOURNAL_ALLOCATION_DELTA,
    };
    unsafe {
        DeviceIoControl(
            handle,
            FSCTL_CREATE_USN_JOURNAL,
            Some(std::ptr::from_ref(&input).cast::<core::ffi::c_void>()),
            std::mem::size_of::<CREATE_USN_JOURNAL_DATA>() as u32,
            None,
            0,
            None,
            None,
        )
    }
}

/// 给一个卷拍一张"现在的 Journal 长什么样"快照：Journal ID + 下一个待写入的
/// USN 位置。MFT 快速枚举刚建完索引时调用这个，把返回值当基线游标存进
/// meta.json——后面每次启动就能从这个基线开始回放追平（设计文档第四节）。
pub(crate) fn snapshot_journal(volume: &VolumeKey) -> Result<UsnCursor> {
    let handle = volume::open_volume_handle(volume)
        .map_err(|e| anyhow::anyhow!(tr!("打开卷句柄失败: {e}")))?;
    let _guard = scopeguard(handle);
    let data = query_or_create_journal(handle)
        .context(crate::i18n::tr_str("查询/创建 USN Journal 失败"))?;
    Ok(UsnCursor {
        journal_id: data.UsnJournalID,
        next_usn: data.NextUsn,
    })
}

fn scopeguard(handle: HANDLE) -> impl Drop {
    struct Guard(HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    Guard(handle)
}

/// 一次 FSCTL_READ_USN_JOURNAL 调用的结果。
struct JournalReadBatch {
    records: Vec<UsnRecord>,
    next_usn: i64,
}

/// 读一批 Journal 记录。`block` 为 false 时非阻塞立即返回（游标补账用，追到
/// 目标 usn 就停）；为 true 时最多阻塞 `LIVE_READ_TIMEOUT_SECS` 秒等新数据
/// （实时监听用）。
fn read_journal_batch(
    handle: HANDLE,
    journal_id: u64,
    start_usn: i64,
    block: bool,
    buf: &mut [u8],
) -> Result<JournalReadBatch> {
    let input = READ_USN_JOURNAL_DATA_V0 {
        StartUsn: start_usn,
        ReasonMask: u32::MAX,
        ReturnOnlyOnClose: 0,
        Timeout: if block { LIVE_READ_TIMEOUT_SECS } else { 0 },
        BytesToWaitFor: if block { 1 } else { 0 },
        UsnJournalID: journal_id,
    };
    let mut bytes_returned: u32 = 0;
    unsafe {
        DeviceIoControl(
            handle,
            FSCTL_READ_USN_JOURNAL,
            Some(std::ptr::from_ref(&input).cast::<core::ffi::c_void>()),
            std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
            Some(buf.as_mut_ptr().cast::<core::ffi::c_void>()),
            buf.len() as u32,
            Some(&mut bytes_returned),
            None,
        )
    }
    .map_err(|e| anyhow::anyhow!(tr!("FSCTL_READ_USN_JOURNAL 失败: {e}")))?;

    if (bytes_returned as usize) < 8 {
        return Ok(JournalReadBatch {
            records: Vec::new(),
            next_usn: start_usn,
        });
    }
    let next_usn = i64::from_ne_bytes(buf[0..8].try_into().expect("8 字节切片"));
    let mut records = Vec::new();
    let mut offset = 8usize;
    let end = bytes_returned as usize;
    while offset + 4 <= end {
        let record_length =
            u32::from_ne_bytes(buf[offset..offset + 4].try_into().expect("4 字节切片")) as usize;
        if record_length == 0 || offset + record_length > end {
            break;
        }
        if let Some(record) = parse_usn_record_v2_bytes(&buf[offset..offset + record_length]) {
            records.push(record);
        }
        offset += record_length;
    }
    Ok(JournalReadBatch { records, next_usn })
}

/// 把翻译层的结果转换为 [`WatchEvent`]。目录新建与目录整体移入统一只发轻量级
/// `WatchEvent::UpsertDir` 标记（交由消费侧 `PendingOp::UpsertTree` 按 `IndexRules`、
/// `.gitignore`/`.dowseignore` 剪枝展开），绝不在 USN 读取线程同步全盘遍历（RED-WATCH-06a）。
fn outcome_to_events(outcome: UsnOutcome) -> Vec<WatchEvent> {
    match outcome {
        UsnOutcome::None => Vec::new(),
        UsnOutcome::Upsert { path, is_dir } => {
            if is_dir {
                vec![WatchEvent::UpsertDir(path)]
            } else {
                vec![WatchEvent::Upsert(path)]
            }
        }
        UsnOutcome::Remove { path, is_dir } => {
            if is_dir {
                vec![WatchEvent::RemoveDir(path)]
            } else {
                vec![WatchEvent::Remove(path)]
            }
        }
        UsnOutcome::Rename {
            from,
            to,
            to_is_dir,
        } => {
            if to_is_dir {
                vec![WatchEvent::RemoveDir(from), WatchEvent::UpsertDir(to)]
            } else {
                vec![WatchEvent::Rename { from, to }]
            }
        }
    }
}

/// 缓存已知不在任何监听根下的外部父目录 FRN 上限，避免整盘后台写入重复触发 `OpenFileById`。
const MAX_OUT_OF_SCOPE_DIR_CACHE: usize = 65_536;

/// 利用已打开的卷句柄按 64 位 FRN 打开目录句柄并反查其规范化磁盘路径（`OpenFileById` + `GetFinalPathNameByHandleW`）。
fn open_dir_path_by_frn(volume_handle: HANDLE, frn: u64) -> Option<PathBuf> {
    let desc = FILE_ID_DESCRIPTOR {
        dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: frn as i64 },
    };
    let handle = unsafe {
        OpenFileById(
            volume_handle,
            &desc,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    }
    .ok()?;
    let _guard = scopeguard(handle);

    let mut buf = vec![0u16; 512];
    let len = unsafe { GetFinalPathNameByHandleW(handle, &mut buf, FILE_NAME_NORMALIZED) } as usize;
    if len == 0 {
        return None;
    }
    if len >= buf.len() {
        buf.resize(len + 1, 0);
        let len2 =
            unsafe { GetFinalPathNameByHandleW(handle, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        if len2 == 0 || len2 >= buf.len() {
            return None;
        }
        buf.truncate(len2);
    } else {
        buf.truncate(len);
    }
    let raw = String::from_utf16_lossy(&buf);
    Some(PathBuf::from(crate::display_path(&raw)))
}

/// 当 USN 记录遇到 `FrnTable` 尚未收录的未知 `parent_frn`（例如目录从根外移入后其深层子目录首次变更）时，
/// 通过 `OpenFileById` 反查该父目录真实路径：若确认落在某个监听根内部且沿途无符号链接/联接点，
/// 则将从监听根到 `parent_frn` 的目录链完整回填进 `FrnTable`。
fn backfill_parent_chain_by_id(
    volume_handle: HANDLE,
    parent_frn: u64,
    roots: &[PathBuf],
    table: &mut FrnTable,
    out_of_scope_dirs: &mut HashSet<u64>,
) {
    if table.in_scope(parent_frn) || out_of_scope_dirs.contains(&parent_frn) {
        return;
    }
    let Some(dir_path) = open_dir_path_by_frn(volume_handle, parent_frn) else {
        return;
    };

    let matched = roots
        .iter()
        .find_map(|r| crate::meta::relative_components_inside(&dir_path, r).map(|rel| (r, rel)));
    let Some((root, rel_components)) = matched else {
        if out_of_scope_dirs.len() >= MAX_OUT_OF_SCOPE_DIR_CACHE {
            out_of_scope_dirs.clear();
        }
        out_of_scope_dirs.insert(parent_frn);
        return;
    };

    let Some(mut cur_parent_frn) = table.root_frn_for_path(root) else {
        return;
    };
    if rel_components.is_empty() {
        return;
    }

    let mut cur_path = root.clone();
    for (idx, comp) in rel_components.iter().enumerate() {
        cur_path.push(comp);
        if crate::cloud::is_symlink_path(&cur_path) {
            out_of_scope_dirs.insert(parent_frn);
            return;
        }
        let this_frn = if idx + 1 == rel_components.len() {
            parent_frn
        } else {
            let Ok(resolved) = crate::mft::resolve_frn(&cur_path) else {
                return;
            };
            resolved
        };
        table.upsert(
            this_frn,
            FrnEntry {
                parent_frn: cur_parent_frn,
                name: comp.clone(),
                is_dir: true,
            },
        );
        cur_parent_frn = this_frn;
    }
}

/// 当一个目录从监听根外（或跨目录）通过 `RENAME_NEW_NAME` 移入监听根内时，其内部原有的多级子目录不会各自产生
/// USN 记录；这里轻量遍历其下非软链、非排除的子目录，将 `(child_frn, parent_frn, name)` 预先补登进 `FrnTable`，
/// 确保即使子目录日后被直接删除（删除时无法再靠 `OpenFileById` 打开句柄），也能准确拼出路径完成清理。
fn populate_moved_in_subdir_frns(dir_frn: u64, dir_path: &Path, table: &mut FrnTable) {
    if crate::cloud::is_symlink_path(dir_path) || crate::secret_guard::is_sensitive_path(dir_path) {
        return;
    }
    let rules = crate::rules::active_rules();
    let mut stack = vec![(dir_frn, dir_path.to_path_buf())];
    while let Some((parent_frn, parent_path)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&parent_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if rules.is_dir_excluded(&name) {
                continue;
            }
            let child_path = entry.path();
            if crate::cloud::is_symlink_path(&child_path)
                || crate::secret_guard::is_sensitive_path(&child_path)
                || crate::cloud::should_skip_path(&child_path, &rules)
            {
                continue;
            }
            if let Ok(child_frn) = crate::mft::resolve_frn(&child_path) {
                table.upsert(
                    child_frn,
                    FrnEntry {
                        parent_frn,
                        name,
                        is_dir: true,
                    },
                );
                stack.push((child_frn, child_path));
            }
        }
    }
}

fn translate_with_backfill(
    volume_handle: HANDLE,
    record: UsnRecord,
    roots: &[PathBuf],
    translator: &mut UsnTranslator,
    out_of_scope_dirs: &mut HashSet<u64>,
) -> UsnOutcome {
    if record.is_dir && record.reason.rename_new_name {
        // 目录移入可能将原本缓存在 out_of_scope_dirs 中的整棵外部目录子树带进监听根，清空负缓存以防陈旧跳过。
        out_of_scope_dirs.clear();
    } else if record.reason.file_create
        || record.reason.rename_new_name
        || record.reason.file_delete
    {
        out_of_scope_dirs.remove(&record.frn);
    }

    if !translator.in_scope(record.parent_frn) && !out_of_scope_dirs.contains(&record.parent_frn) {
        backfill_parent_chain_by_id(
            volume_handle,
            record.parent_frn,
            roots,
            translator.table_mut(),
            out_of_scope_dirs,
        );
    }

    let is_dir_move_in = record.is_dir && record.reason.rename_new_name;
    let record_frn = record.frn;
    let outcome = translator.translate(record);
    if is_dir_move_in {
        match &outcome {
            UsnOutcome::Upsert {
                path: dir_path,
                is_dir: true,
            }
            | UsnOutcome::Rename {
                to: dir_path,
                to_is_dir: true,
                ..
            } => {
                populate_moved_in_subdir_frns(record_frn, dir_path, translator.table_mut());
            }
            _ => {}
        }
    }
    outcome
}

/// 一次性游标补账的统计。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct CatchupStats {
    pub records_read: usize,
    pub upserted: usize,
    pub removed: usize,
    pub skipped: usize,
}

/// 游标补账：从持久化的 `cursor` 回放到调用时刻的 Journal 位置，秒级追平
/// （设计文档第四节"启动时"）。回放期间产出的变更先过防抖队列合并去重
/// （同一路径来回改多次只留最终态），再一次性 apply——不是给 updater 逐条
/// commit，避免上千条历史记录拖慢启动。
///
/// 返回新的游标位置——调用方负责在这批 apply 成功之后才持久化它（"先
/// commit 索引、后写游标"，见设计文档第四节；这个函数不落盘，落盘是调用方
/// 的事，保持这层职责单一)。
///
/// `stop` 中途置位就保存已写好的部分并返回 `None`：游标不前移，下次从头重放，重复写无害。
pub(crate) fn catchup(
    volume: &VolumeKey,
    roots: &[PathBuf],
    table: &mut FrnTable,
    cursor: UsnCursor,
    updater: &mut IndexUpdater,
    stop: &AtomicBool,
    on_progress: &mut dyn FnMut(IndexProgress),
) -> Result<Option<(CatchupStats, UsnCursor)>> {
    let handle = crate::volume::open_volume_handle(volume)
        .map_err(|e| anyhow::anyhow!(tr!("打开卷句柄失败: {e}")))?;
    let _guard = scopeguard(handle);

    let live = query_journal(handle).context(crate::i18n::tr_str("查询 USN Journal 失败"))?;
    let target_usn = live.NextUsn;

    let mut translator = UsnTranslator::new(std::mem::take(table));
    let mut out_of_scope_dirs: HashSet<u64> = HashSet::new();
    let mut debouncer = Debouncer::new(roots.to_vec()).ignoring_storage_of(updater.index_dir());
    let mut buf = vec![0u8; READ_BUFFER_SIZE];
    let mut stats = CatchupStats::default();
    let mut current_usn = cursor.next_usn;

    while current_usn < target_usn {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let batch = read_journal_batch(handle, cursor.journal_id, current_usn, false, &mut buf)?;
        if batch.records.is_empty() && batch.next_usn <= current_usn {
            break; // 没有更多可读的了（正常收尾，不算错误）
        }
        for record in batch.records {
            stats.records_read += 1;
            let outcome = translate_with_backfill(
                handle,
                record,
                roots,
                &mut translator,
                &mut out_of_scope_dirs,
            );
            for event in outcome_to_events(outcome) {
                debouncer.push(event);
            }
        }
        current_usn = batch.next_usn;
    }

    *table = translator.into_table();

    if !debouncer.is_empty() {
        let changes = debouncer.drain();
        let save_interval = crate::rules::load_rules(updater.index_dir()).save_interval();
        let total = changes.len();
        let mut written = 0;
        while written < changes.len() {
            let part = updater
                .apply_part(&changes[written..], save_interval, Some(stop), |mut p| {
                    // 含目录展开时 `processed` 数的是文件，总数事先不知道。
                    if p.total.is_some() {
                        p.processed += written;
                        p.total = Some(total);
                    }
                    on_progress(p);
                })
                .context(crate::i18n::tr_str("游标补账提交失败"))?;
            written += part.done;
            stats.upserted += part.outcome.upserted;
            stats.removed += part.outcome.removed;
            stats.skipped += part.outcome.skipped;
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
        }
    }

    Ok(Some((
        stats,
        UsnCursor {
            journal_id: cursor.journal_id,
            next_usn: current_usn,
        },
    )))
}

/// 一个卷做 live 监听前的起始状态：从哪个 usn 开始读、这个 Journal 的 ID、
/// 以及接力过来的 FrnTable（MFT 枚举或游标补账建好的，不重新枚举一遍）。
pub(crate) struct VolumeStart {
    pub table: FrnTable,
    pub journal_id: u64,
    pub start_usn: i64,
}

/// 给快车道的每个卷建立监听前的起始状态：有可用游标就 MFT 重建路径表 +
/// 游标补账精确追平；没有可用游标（第一次跑，或者 Journal 被重建/回绕过）
/// 就退回 mtime 全扫对账，同时趁机拍一个新的游标基线（设计文档第四节）。
///
/// 每卷一次 MFT 枚举——不管走哪条子路径都需要新鲜的 FrnTable（进程重启后
/// 内存里的旧表已经没了，没有更省事的办法接力），但枚举本身很快（性能预算
/// 100 万条 < 5s），代价可以接受；真正被游标省下来的是"要不要把这个卷的
/// 每个文件都拿去跟索引比对 mtime/size"这一步。
pub(crate) fn bootstrap_fast_roots(
    index_dir: &std::path::Path,
    fast_roots: &[PathBuf],
    updater: &Arc<Mutex<IndexUpdater>>,
    stop: &AtomicBool,
    on_progress: &mut dyn FnMut(WatchProgress),
) -> Result<HashMap<VolumeKey, VolumeStart>> {
    let mut by_volume: HashMap<VolumeKey, Vec<PathBuf>> = HashMap::new();
    for root in fast_roots {
        if let Some(vol) = volume::volume_key(root) {
            by_volume.entry(vol).or_default().push(root.clone());
        }
    }

    let expected_gen = crate::meta::active_generation_id(index_dir);
    let persisted = crate::meta::load_usn_cursors(index_dir);
    let mut starts = HashMap::new();

    for (vol, vol_roots) in by_volume {
        if stop.load(Ordering::Relaxed) {
            return Ok(starts);
        }
        let handle = volume::open_volume_handle(&vol)
            .map_err(|e| anyhow::anyhow!(tr!("打开卷句柄失败 {vol}: {e}")))?;
        let live = query_journal(handle).context(crate::i18n::tr_str("查询 USN Journal 失败"))?;
        unsafe {
            let _ = CloseHandle(handle);
        }

        let usable_cursor = persisted.get(&vol).copied().filter(|c| {
            crate::cursor::cursor_is_usable(*c, live.UsnJournalID, live.LowestValidUsn)
        });

        let start = match usable_cursor {
            Some(cursor) => {
                let (mut table, _files, stats) = crate::mft::enumerate(&vol, &vol_roots)
                    .with_context(|| tr!("游标补账前的 MFT 枚举失败: {vol}"))?;
                crate::diag::log_info(
                    "usn",
                    tr!(
                        "{vol}: 游标有效，MFT 重建路径表（{} 条）后按游标回放补账",
                        stats.matched
                    ),
                );
                let caught_up = {
                    let mut guard = updater.lock().unwrap_or_else(|e| e.into_inner());
                    // 一个卷上的几个目录一起补账，拿第一个代表。
                    let root = &vol_roots[0];
                    let caught_up = catchup(
                        &vol,
                        &vol_roots,
                        &mut table,
                        cursor,
                        &mut guard,
                        stop,
                        &mut |progress| {
                            on_progress(WatchProgress::Syncing {
                                root: root.clone(),
                                progress,
                            });
                        },
                    );
                    on_progress(WatchProgress::SyncEnded { root: root.clone() });
                    caught_up
                };
                let Some((catchup_stats, new_cursor)) = caught_up? else {
                    return Ok(starts);
                };
                crate::diag::log_info(
                    "usn",
                    tr!(
                        "{vol}: 游标补账完成，读 {} 条记录，收录 {} / 删除 {} / 跳过 {}",
                        catchup_stats.records_read,
                        catchup_stats.upserted,
                        catchup_stats.removed,
                        catchup_stats.skipped
                    ),
                );
                crate::meta::save_usn_cursor_if_generation(
                    index_dir,
                    &vol,
                    new_cursor,
                    expected_gen.as_deref(),
                );
                // 回放不会重新评估存量文件，改过策略的根在这里补一次完整对账。
                let changed = vol_roots
                    .iter()
                    .filter(|root| crate::meta::needs_resync(index_dir, root));
                if !reconcile_roots(changed, updater, stop, on_progress) {
                    return Ok(starts);
                }
                VolumeStart {
                    table,
                    journal_id: new_cursor.journal_id,
                    start_usn: new_cursor.next_usn,
                }
            }
            None => {
                crate::diag::log_info(
                    "usn",
                    tr!("{vol}: 无可用游标（首次启动或已过期），退回 mtime 全扫对账"),
                );
                if !reconcile_roots(&vol_roots, updater, stop, on_progress) {
                    return Ok(starts);
                }
                let (table, _files, stats) = crate::mft::enumerate(&vol, &vol_roots)
                    .with_context(|| tr!("建立快速路径基线的 MFT 枚举失败: {vol}"))?;
                let fresh_cursor = UsnCursor {
                    journal_id: live.UsnJournalID,
                    next_usn: live.NextUsn,
                };
                crate::diag::log_info(
                    "usn",
                    tr!(
                        "{vol}: 已建立新的 USN 游标基线（MFT 重建路径表 {} 条）",
                        stats.matched
                    ),
                );
                crate::meta::save_usn_cursor_if_generation(
                    index_dir,
                    &vol,
                    fresh_cursor,
                    expected_gen.as_deref(),
                );
                VolumeStart {
                    table,
                    journal_id: fresh_cursor.journal_id,
                    start_usn: fresh_cursor.next_usn,
                }
            }
        };
        starts.insert(vol, start);
    }

    Ok(starts)
}

/// 逐个完整对账，单个根失败只记日志。中途收到停止信号时返回 `false`：没对完账就
/// 不能存游标，否则剩下的差异下次不会再查。
fn reconcile_roots<'a>(
    roots: impl IntoIterator<Item = &'a PathBuf>,
    updater: &Mutex<IndexUpdater>,
    stop: &AtomicBool,
    on_progress: &mut dyn FnMut(WatchProgress),
) -> bool {
    for root in roots {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        if let Err(err) = crate::reconcile::reconcile_shared(root, updater, stop, on_progress) {
            crate::diag::log_warn(
                "usn",
                tr!(
                    "启动对账 {} 失败: {err:#}",
                    crate::display_path(&root.to_string_lossy())
                ),
            );
        }
    }
    !stop.load(Ordering::Relaxed)
}

/// 快车道的 live 监听：`bootstrap_fast_roots` 建好起始状态后调用。把
/// USN 游标持久化钩进 `on_progress`——每批 commit 成功后才把游标往前推
/// （"先 commit 索引、后写游标"，设计文档第四节），钩子本身很薄，实际的
/// 先后顺序保证来自 [`CursorSync`] 的设计（见 cursor.rs 的文档）。
pub(crate) fn run_fast_lane(
    index_dir: &std::path::Path,
    fast_roots: &[PathBuf],
    volume_starts: HashMap<VolumeKey, VolumeStart>,
    updater: Arc<Mutex<IndexUpdater>>,
    stop: Arc<AtomicBool>,
    on_progress: Arc<dyn Fn(crate::watch::WatchProgress) + Send + Sync>,
) -> Result<()> {
    let journal_ids: HashMap<VolumeKey, u64> = volume_starts
        .iter()
        .map(|(vol, start)| (vol.clone(), start.journal_id))
        .collect();

    let expected_gen = crate::meta::active_generation_id(index_dir);
    let cursor_sync = Arc::new(CursorSync::new());
    let fatal_error: Arc<Mutex<Option<anyhow::Error>>> = Arc::new(Mutex::new(None));
    let source = UsnEventSource::new(
        volume_starts,
        cursor_sync.clone(),
        fatal_error.clone(),
        stop.clone(),
    );
    let index_dir = index_dir.to_path_buf();

    let watch_res = crate::watch::run_watch(source, fast_roots, updater, stop, move |progress| {
        match &progress {
            crate::watch::WatchProgress::Received(_) => cursor_sync.on_received(),
            crate::watch::WatchProgress::Committed { .. } => {
                for (volume, next_usn) in cursor_sync.on_committed() {
                    if let Some(&journal_id) = journal_ids.get(&volume) {
                        crate::meta::save_usn_cursor_if_generation(
                            &index_dir,
                            &volume,
                            UsnCursor {
                                journal_id,
                                next_usn,
                            },
                            expected_gen.as_deref(),
                        );
                    }
                }
            }
            _ => {}
        }
        on_progress(progress);
    });

    if let Some(err) = fatal_error.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return Err(err);
    }
    watch_res
}

/// 基于 USN Journal 的事件源：实现 [`EventSource`]/[`WatchGuard`]，接进现有
/// `run_watch` 流水线（设计文档"与现有架构的关系"一节："事件源只需产出
/// WatchEvent，防抖、合并、水位、增量更新全部复用"）。
pub(crate) struct UsnEventSource {
    volumes: Mutex<HashMap<VolumeKey, VolumeStart>>,
    cursor_sync: Arc<CursorSync>,
    fatal_error: Arc<Mutex<Option<anyhow::Error>>>,
    external_stop: Arc<AtomicBool>,
}

impl UsnEventSource {
    pub fn new(
        volumes: HashMap<VolumeKey, VolumeStart>,
        cursor_sync: Arc<CursorSync>,
        fatal_error: Arc<Mutex<Option<anyhow::Error>>>,
        external_stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            volumes: Mutex::new(volumes),
            cursor_sync,
            fatal_error,
            external_stop,
        }
    }
}

impl EventSource for UsnEventSource {
    fn watch(&self, roots: &[PathBuf], tx: Sender<WatchEvent>) -> Result<Box<dyn WatchGuard>> {
        let mut by_volume: HashMap<VolumeKey, Vec<PathBuf>> = HashMap::new();
        for root in roots {
            if let Some(vol) = volume::volume_key(root) {
                by_volume.entry(vol).or_default().push(root.clone());
            }
        }

        let reader_stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        let mut starts = self.volumes.lock().expect("usn volumes mutex poisoned");

        for (vol, vol_roots) in by_volume {
            let Some(start) = starts.remove(&vol) else {
                crate::diag::log_warn(
                    "usn",
                    tr!("USN 事件源：{vol} 没有可用的起始状态（未做过 MFT 枚举/游标补账），跳过"),
                );
                continue;
            };
            let handle = SendHandle(
                volume::open_volume_handle(&vol)
                    .map_err(|e| anyhow::anyhow!(tr!("打开卷句柄失败 {vol}: {e}")))?,
            );
            let tx = tx.clone();
            let reader_stop = reader_stop.clone();
            let external_stop = self.external_stop.clone();
            let fatal_error = self.fatal_error.clone();
            let cursor_sync = self.cursor_sync.clone();
            let join = std::thread::spawn(move || {
                run_reader_loop(
                    vol,
                    vol_roots,
                    handle,
                    start,
                    tx,
                    reader_stop,
                    external_stop,
                    fatal_error,
                    cursor_sync,
                );
            });
            handles.push(join);
        }
        drop(starts);

        Ok(Box::new(UsnGuard {
            stop: reader_stop,
            handles,
        }))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_reader_loop(
    vol: VolumeKey,
    roots: Vec<PathBuf>,
    handle: SendHandle,
    start: VolumeStart,
    tx: Sender<WatchEvent>,
    reader_stop: Arc<AtomicBool>,
    external_stop: Arc<AtomicBool>,
    fatal_error: Arc<Mutex<Option<anyhow::Error>>>,
    cursor_sync: Arc<CursorSync>,
) {
    let handle = handle.0;
    let mut translator = UsnTranslator::new(start.table);
    let mut out_of_scope_dirs: HashSet<u64> = HashSet::new();
    let mut current_usn = start.start_usn;
    let mut buf = vec![0u8; READ_BUFFER_SIZE];

    while !reader_stop.load(Ordering::Relaxed) && !external_stop.load(Ordering::Relaxed) {
        let batch = match read_journal_batch(handle, start.journal_id, current_usn, true, &mut buf)
        {
            Ok(b) => b,
            Err(err) => {
                if reader_stop.load(Ordering::Relaxed) || external_stop.load(Ordering::Relaxed) {
                    break;
                }
                crate::diag::log_warn(
                    "usn",
                    tr!("USN Journal 读取出错（{vol}）：{err:#}，退出快车道并触发慢车道降级补账"),
                );
                let mut slot = fatal_error.lock().unwrap_or_else(|e| e.into_inner());
                if slot.is_none() {
                    *slot = Some(err.context(tr!("USN Journal 运行期读取失败 ({vol})")));
                }
                reader_stop.store(true, Ordering::Relaxed);
                break;
            }
        };
        for record in batch.records {
            let record_usn = record.usn;
            let outcome = translate_with_backfill(
                handle,
                record,
                &roots,
                &mut translator,
                &mut out_of_scope_dirs,
            );
            for event in outcome_to_events(outcome) {
                if cursor_sync
                    .record_and_send(vol.clone(), record_usn, event, &tx)
                    .is_err()
                {
                    // 接收端（run_watch 主循环）已经退出，读取线程也该收工了。
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    return;
                }
            }
        }
        current_usn = batch.next_usn;
    }

    unsafe {
        let _ = CloseHandle(handle);
    }
}

struct UsnGuard {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
}

impl WatchGuard for UsnGuard {}

impl Drop for UsnGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for handle in self.handles.drain(..) {
            join_cancelling_io(handle);
        }
    }
}

/// 等线程结束，同时打断它正卡着的同步读取。线程可能刚好还没进入读取，所以要反复打断。
fn join_cancelling_io(thread: JoinHandle<()>) {
    while !thread.is_finished() {
        // 没有正在进行的读取时会报错，不用管。
        let _ = unsafe { CancelSynchronousIo(HANDLE(thread.as_raw_handle())) };
        std::thread::sleep(CANCEL_INTERVAL);
    }
    let _ = thread.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{RootOptions, needs_resync, set_root_options};
    use crate::ocr_queue::OcrQueue;

    fn ocr(enabled: bool) -> RootOptions {
        RootOptions {
            respect_gitignore: None,
            ocr_enabled: Some(enabled),
            ..Default::default()
        }
    }

    /// 关着 OCR 建好的索引，根目录里有一张没收录的图片。
    fn indexed_without_ocr() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        let index_dir = tempfile::tempdir().unwrap();
        let root = tempfile::Builder::new()
            .prefix("dowse-resync-")
            .tempdir()
            .unwrap();
        let path = root.path().canonicalize().unwrap();
        std::fs::write(path.join("note.md"), "note").unwrap();
        std::fs::write(path.join("scan.png"), b"fake-png-bytes").unwrap();
        crate::rebuild_index_with_options_and_progress(index_dir.path(), &path, ocr(false), |_| {})
            .unwrap();
        assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 0);
        (index_dir, root, path)
    }

    #[test]
    fn enabling_ocr_later_queues_existing_images() {
        let (index_dir, _root, path) = indexed_without_ocr();
        assert!(!needs_resync(index_dir.path(), &path));
        set_root_options(index_dir.path(), &path, ocr(true)).unwrap();
        assert!(needs_resync(index_dir.path(), &path));

        let updater = Mutex::new(IndexUpdater::open(index_dir.path()).unwrap());
        let stopped = AtomicBool::new(true);
        assert!(!reconcile_roots([&path], &updater, &stopped, &mut |_| {}));
        assert!(
            needs_resync(index_dir.path(), &path),
            "没跑完的对账要留到下次启动"
        );

        assert!(reconcile_roots(
            [&path],
            &updater,
            &AtomicBool::new(false),
            &mut |_| {}
        ));
        assert!(!needs_resync(index_dir.path(), &path));
        assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 1);
    }

    /// 走真实的 USN 日志和 MFT 枚举，盘大时要几分钟。
    #[test]
    #[ignore = "需要管理员权限"]
    fn valid_cursor_still_resyncs_a_root_with_new_options() {
        let (index_dir, _root, path) = indexed_without_ocr();
        let updater = Arc::new(Mutex::new(IndexUpdater::open(index_dir.path()).unwrap()));
        let stop = AtomicBool::new(false);
        let roots = [path.clone()];
        bootstrap_fast_roots(index_dir.path(), &roots, &updater, &stop, &mut |_| {}).unwrap();
        assert!(!crate::meta::load_usn_cursors(index_dir.path()).is_empty());

        set_root_options(index_dir.path(), &path, ocr(true)).unwrap();
        bootstrap_fast_roots(index_dir.path(), &roots, &updater, &stop, &mut |_| {}).unwrap();
        assert!(!needs_resync(index_dir.path(), &path));
        assert_eq!(OcrQueue::for_index_dir(index_dir.path()).pending_len(), 1);
    }

    #[test]
    fn a_thread_stuck_in_a_read_can_be_joined() {
        let (mut reader, _writer) = std::io::pipe().unwrap();
        let thread = std::thread::spawn(move || {
            // 永远等不到数据，只有被打断才会返回。
            let _ = std::io::Read::read(&mut reader, &mut [0u8; 1]);
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        let (done, joined) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            join_cancelling_io(thread);
            let _ = done.send(());
        });
        assert!(
            joined
                .recv_timeout(std::time::Duration::from_secs(10))
                .is_ok()
        );
    }

    #[test]
    fn outcome_to_events_emits_upsert_dir_without_synchronous_disk_walk() {
        let dir_path = PathBuf::from(r"C:\watch\big_moved_dir");
        assert_eq!(
            outcome_to_events(UsnOutcome::Upsert {
                path: dir_path.clone(),
                is_dir: true,
            }),
            vec![WatchEvent::UpsertDir(dir_path.clone())],
            "目录新建/移入必须只发轻量 UpsertDir 标记，不得在 USN 读取线程同步遍历磁盘"
        );

        let old_dir = PathBuf::from(r"C:\watch\old_dir");
        assert_eq!(
            outcome_to_events(UsnOutcome::Rename {
                from: old_dir.clone(),
                to: dir_path.clone(),
                to_is_dir: true,
            }),
            vec![
                WatchEvent::RemoveDir(old_dir),
                WatchEvent::UpsertDir(dir_path),
            ]
        );
    }

    #[test]
    fn populate_moved_in_subdir_frns_registers_nested_dirs_and_skips_excluded_and_junctions()
    -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = sandbox.path().join("root");
        let outside = sandbox.path().join("outside");
        let moved_dir = root.join("pkg");
        let deep_dir = moved_dir.join("sub1").join("sub2");
        let excluded_dir = moved_dir.join("node_modules").join("inner");
        std::fs::create_dir_all(&deep_dir)?;
        std::fs::create_dir_all(&excluded_dir)?;
        std::fs::create_dir_all(outside.join("secret_sub"))?;

        let junc = moved_dir.join("junc_out");
        let mk = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&outside)
            .output()?;
        assert!(mk.status.success());

        let root_frn = crate::mft::resolve_frn(&root)?;
        let pkg_frn = crate::mft::resolve_frn(&moved_dir)?;
        let deep_frn = crate::mft::resolve_frn(&deep_dir)?;
        let excluded_frn = crate::mft::resolve_frn(&excluded_dir)?;
        let junc_frn = crate::mft::resolve_frn(&junc)?;

        let mut table = FrnTable::new();
        table.register_root(root_frn, root.clone());
        table.upsert(
            pkg_frn,
            FrnEntry {
                parent_frn: root_frn,
                name: "pkg".to_string(),
                is_dir: true,
            },
        );

        populate_moved_in_subdir_frns(pkg_frn, &moved_dir, &mut table);

        assert_eq!(
            table.reconstruct_path(deep_frn),
            Some(deep_dir),
            "移入目录的多级嵌套子目录 FRN 应被自动补登到 FrnTable"
        );
        assert_eq!(
            table.reconstruct_path(excluded_frn),
            None,
            "排除目录 node_modules 不应挂载进 FrnTable"
        );
        assert_eq!(
            table.reconstruct_path(junc_frn),
            None,
            "目录联接点不应挂载进 FrnTable"
        );
        Ok(())
    }
}
