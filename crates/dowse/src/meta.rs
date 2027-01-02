//! 索引目录旁的元数据文件（`<index_dir>-meta.json`）：schema 版本号、已注册
//! 的索引根目录列表（[`IndexMeta::roots`]）、每个卷的 USN 游标基线。打开索引
//! 前用 [`ensure_schema_version`] 校验版本，不匹配就报错提示重建，不做静默
//! 迁移。[`registered_roots`] 是对外读根列表的入口。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::cursor::{UsnCursor, VolumeKey};

/// 代际全量重建存放各代 tantivy 索引的子目录名（`<index_dir>/generations/<gen_id>`）。
pub(crate) const GENERATIONS_SUBDIR: &str = "generations";

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// schema 版本号：字段定义每次不兼容变更就 +1。里程碑 3 给 schema 加了
/// mtime/size 两个字段，从里程碑 1 的隐式 v1 升到 v2。v0.5.0 给 mtime/size
/// 补上 FAST 属性（排序器需要）、新增 kind 字段（为里程碑 4 OCR 预留），
/// 再从 v2 升到 v3。v4 换了内容分词器：汉字仍交 jieba，非汉字改成按字母数字
/// 切词并统一小写——token 边界跟 v3 不一样，旧倒排索引搜不准，必须重建。
/// v5 为查询语法升级新增 path_text 字段（path 的 jieba 分词镜像），让查询串里的
/// `path:关键词` 能在查询层按路径子串命中——旧索引里没有这个字段，搜 `path:` 只会
/// 空转，所以也算不兼容变更，从 v4 升到 v5。（mtime:/size: 的范围过滤没有另立字段：
/// mtime/size 从 v3 起就是 FAST，tantivy 0.26 的 RangeQuery 直接走 fast field 扫描，
/// 无需额外索引属性。）
/// v6 新增 CJK 逐字位置字段和非 CJK edge-ngram 前缀字段，把普通输入的稳定召回
/// 与 jieba 相关性分词拆开；旧索引没有这些 autocomplete 字段，必须重建。
/// （忽略变音符号的检索没有升版本号：带符号的词只是多存一份归一写法，查询时两种写法都试，
/// 旧索引照常可用，见 `crate::fold`。）
/// 打开索引时版本对不上就要求重建，不做静默迁移、不做自动升级——旧字段布局
/// 搜出来的结果不可靠，宁可让用户重建一次。
pub(crate) const SCHEMA_VERSION: u32 = 6;

/// 索引目录旁的元数据：schema 版本号 + 已注册的索引根目录列表 + 每个卷的
/// USN 游标（里程碑 6）。
///
/// `usn_cursors` 特意不参与 schema 版本号——它是"能不能走快速追平"的可选
/// 优化信息，不是索引字段布局，读不到/读到旧格式（没这个字段）都不该逼用户
/// 重建索引，`#[serde(default)]` 让旧 meta.json 静默补一个空表，退回到
/// mtime 全扫对账，行为上等价于这个卷从来没走过快速路径。
///
/// `roots` 的写入语义在多根索引（里程碑 7）之后从"单根整体替换"升级为
/// "逐根增删"：全量重建（`finish_rebuild`）仍然整份覆盖，但 `append_root`/
/// `remove_root` 只增删列表里的一项，其余字段原样保留。字段本身的类型/
/// 序列化格式完全没变（一直就是 `Vec<PathBuf>`），旧版本写的单根 meta.json
/// 不需要任何迁移，读出来就是一个长度为 1 的列表，向后兼容是自动的。
/// 单个根目录的独立索引策略（覆盖全局默认行为）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootOptions {
    /// 是否尊重该根目录下的 `.gitignore`（含所在 Git 仓根的 `.gitignore`）。
    /// `None` 表示继承全局 `IndexRules::respect_gitignore`；`.dowseignore` 始终生效。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respect_gitignore: Option<bool>,
    /// 是否对该根目录启用离线 OCR（图片文件与无文本层扫描件 PDF）。
    /// `None` 表示默认开启；设为 `Some(false)` 可在纯代码仓完全跳过图片与扫描件 OCR。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_enabled: Option<bool>,
    /// 是否读取该根目录下视频里的字幕和 MP3 的标签。`None` 表示默认关闭：没有字幕索引的 MKV 要整个扫一遍，
    /// 机械硬盘上很慢。文件名始终可搜，不受这个开关影响。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_text_enabled: Option<bool>,
}

impl RootOptions {
    /// 解析该根目录实际生效的 `.gitignore` 开关（未单独覆盖时回落全局规则）。
    pub fn effective_respect_gitignore(&self, rules: &crate::rules::IndexRules) -> bool {
        self.respect_gitignore.unwrap_or(rules.respect_gitignore)
    }

    /// 解析该根目录实际生效的离线 OCR 开关（默认开启）。
    pub fn effective_ocr_enabled(&self) -> bool {
        self.ocr_enabled.unwrap_or(true)
    }

    /// 解析该根目录是否读取视频里的字幕和 MP3 的标签（默认关闭）。
    pub fn effective_media_text_enabled(&self) -> bool {
        self.media_text_enabled.unwrap_or(false)
    }

    /// 是否全部为默认继承态（未配置任何覆写项）。
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexMeta {
    pub schema_version: u32,
    pub roots: Vec<PathBuf>,
    #[serde(default)]
    pub usn_cursors: HashMap<VolumeKey, UsnCursor>,
    /// 当前激活的索引代际 ID（位于 `<index_dir>/generations/<active_generation>`）。
    ///
    /// `None` 表示旧版平铺布局（tantivy 文件直接放在 `<index_dir>` 根目录），
    /// 保持 100% 向后兼容；从 #52 起每次全量重建都在新代际目录内构建、校验通过后
    /// 再借由原子替换 `meta.json` 一次性切换生效，不再先删旧索引再建。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_generation: Option<String>,
    /// 按根目录保存的独立策略覆盖（例如关闭代码仓的图片 OCR 或单独开关 `.gitignore`）。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub root_options: HashMap<String, RootOptions>,
    /// 改过策略、还没按新策略完整对账过的根。
    ///
    /// 游标回放只看得到变化过的文件，不会回头处理存量；要等一次成功的 `reconcile` 才能划掉。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resync_roots: Vec<PathBuf>,
    /// 各根目录所在卷的标识（见 [`crate::volume::volume_id`]），键是 [`normalize_path_key`]。
    /// 旧索引没有这一项，下次同步成功时补上。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub root_volumes: HashMap<String, String>,
}

impl IndexMeta {
    /// 某个根目录建索引时所在卷的标识。
    pub(crate) fn volume_of_root(&self, root: &Path) -> Option<&str> {
        self.root_volumes
            .get(&normalize_path_key(root))
            .map(String::as_str)
    }

    pub(crate) fn set_volume_of_root(&mut self, root: &Path, id: Option<String>) {
        let key = normalize_path_key(root);
        match id {
            Some(id) => self.root_volumes.insert(key, id),
            None => self.root_volumes.remove(&key),
        };
    }

    /// `root` 所在的卷是否在线、是否还是原来那个。
    pub(crate) fn volume_presence(&self, root: &Path) -> crate::volume::VolumePresence {
        crate::volume::volume_presence(root, self.volume_of_root(root))
    }

    /// 查询某个根目录对应的独立策略；若未单独配置则返回全 `None` 默认态。
    pub(crate) fn options_for_root(&self, root: &Path) -> RootOptions {
        for (k, opts) in &self.root_options {
            if same_root_path(Path::new(k), root) {
                return *opts;
            }
        }
        RootOptions::default()
    }

    /// 写入或清除某个根目录的独立策略（先清理大小写/`\\?\` 前缀各异的旧键，避免重复）。
    pub(crate) fn set_options_for_root(&mut self, root: &Path, opts: RootOptions) {
        self.root_options
            .retain(|k, _| !same_root_path(Path::new(k), root));
        if !opts.is_default() {
            let key = crate::display_path(&best_effort_normalize(root).to_string_lossy());
            self.root_options.insert(key, opts);
        }
    }

    fn needs_resync(&self, root: &Path) -> bool {
        self.resync_roots.iter().any(|r| same_root_path(r, root))
    }

    /// 已注册的根换成新策略；实际生效的开关变了就记下需要完整对账。
    fn change_options_for_root(&mut self, index_dir: &Path, root: &Path, opts: RootOptions) {
        let rules = crate::rules::load_rules(index_dir);
        let effective = |opts: RootOptions| {
            (
                opts.effective_respect_gitignore(&rules),
                opts.effective_ocr_enabled(),
                opts.effective_media_text_enabled(),
            )
        };
        if effective(self.options_for_root(root)) != effective(opts) && !self.needs_resync(root) {
            self.resync_roots.push(root.to_path_buf());
        }
        self.set_options_for_root(root, opts);
    }
}

/// meta.json 放在索引目录的**兄弟**位置（`<index_dir>-meta.json`），不是塞进
/// 索引目录里：tantivy 自己在索引目录里也维护一个 `meta.json`，同名会撞车。
fn meta_path(index_dir: &Path) -> PathBuf {
    let stem = index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index");
    index_dir.with_file_name(format!("{stem}-meta.json"))
}

pub(crate) fn load_meta(index_dir: &Path) -> Result<IndexMeta> {
    let path = meta_path(index_dir);
    let bytes = std::fs::read(&path).with_context(|| {
        tr!(
            "读不到索引元数据 {}——索引可能是旧版本或已损坏，请重建索引",
            path.display()
        )
    })?;
    serde_json::from_slice(&bytes).context(crate::i18n::tr_str("索引元数据解析失败，请重建索引"))
}

pub(crate) fn meta_lock_sibling_path(index_dir: &Path) -> PathBuf {
    let stem = index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index");
    index_dir.with_file_name(format!("{stem}-meta.lock"))
}

pub(crate) fn writer_lock_sibling_path(index_dir: &Path) -> PathBuf {
    let stem = index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index");
    index_dir.with_file_name(format!("{stem}-writer.lock"))
}

/// 索引排他写入锁被其它进程/线程占用的结构化错误。
#[derive(Debug)]
pub(crate) struct WriterLockBusyError {
    index_dir: PathBuf,
}

impl std::fmt::Display for WriterLockBusyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            tr!(
                "索引写入锁正被后台监听或桌面端进程占用 (LockBusy): {}",
                crate::display_path(&self.index_dir.to_string_lossy())
            )
        )
    }
}

impl std::error::Error for WriterLockBusyError {}

/// 判断一个错误是否由跨进程索引排他写入锁冲突（`LockBusy`）引起。
///
/// 供 CLI（如 `dowse index` 提示先退出托盘监听）与桌面端并发防护识别使用。
pub fn is_writer_lock_busy(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|cause| cause.downcast_ref::<WriterLockBusyError>().is_some())
        || format!("{err:#}").contains("LockBusy")
}

#[cfg(windows)]
mod file_lock {
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    const FILE_SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;
    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;

    #[repr(C)]
    #[derive(Default)]
    struct RawOverlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut core::ffi::c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LockFileEx(
            h_file: *mut core::ffi::c_void,
            dw_flags: u32,
            dw_reserved: u32,
            n_number_of_bytes_to_lock_low: u32,
            n_number_of_bytes_to_lock_high: u32,
            lp_overlapped: *mut RawOverlapped,
        ) -> i32;
        fn UnlockFileEx(
            h_file: *mut core::ffi::c_void,
            dw_reserved: u32,
            n_number_of_bytes_to_unlock_low: u32,
            n_number_of_bytes_to_unlock_high: u32,
            lp_overlapped: *mut RawOverlapped,
        ) -> i32;
    }

    pub(super) struct OsLockFile {
        file: File,
    }

    impl OsLockFile {
        pub(super) fn try_acquire_nonblocking(lock_path: &Path) -> std::io::Result<Option<Self>> {
            if let Some(parent) = lock_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(FILE_SHARE_ALL)
                .open(lock_path)?;
            let mut overlapped = RawOverlapped::default();
            let ok = unsafe {
                LockFileEx(
                    file.as_raw_handle(),
                    LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                    0,
                    1,
                    0,
                    &mut overlapped,
                )
            };
            if ok != 0 {
                return Ok(Some(Self { file }));
            }
            let err = std::io::Error::last_os_error();
            if matches!(
                err.raw_os_error(),
                Some(ERROR_LOCK_VIOLATION | ERROR_SHARING_VIOLATION)
            ) {
                Ok(None)
            } else {
                Err(err)
            }
        }
    }

    impl Drop for OsLockFile {
        fn drop(&mut self) {
            let mut overlapped = RawOverlapped::default();
            unsafe {
                let _ = UnlockFileEx(self.file.as_raw_handle(), 0, 1, 0, &mut overlapped);
            }
        }
    }
}

#[cfg(not(windows))]
mod file_lock {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    static HELD_LOCKS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

    pub(super) struct OsLockFile {
        key: PathBuf,
    }

    impl OsLockFile {
        pub(super) fn try_acquire_nonblocking(lock_path: &Path) -> std::io::Result<Option<Self>> {
            if let Some(parent) = lock_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            let _ = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(lock_path)?;
            let key = super::best_effort_normalize(lock_path);
            let set = HELD_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
            let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
            if guard.insert(key.clone()) {
                Ok(Some(Self { key }))
            } else {
                Ok(None)
            }
        }
    }

    impl Drop for OsLockFile {
        fn drop(&mut self) {
            if let Some(set) = HELD_LOCKS.get() {
                set.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&self.key);
            }
        }
    }
}

/// 跨进程索引级排他写入锁守卫（`<stem>-writer.lock`），Drop 时自动释放。
pub(crate) struct WriterLockGuard {
    _inner: file_lock::OsLockFile,
}

/// 跨进程元数据 RMW 互斥锁守卫（`<stem>-meta.lock`），Drop 时自动释放。
pub(crate) struct MetaLockGuard {
    _inner: file_lock::OsLockFile,
}

/// 获取指定 `index_dir` 的排他写入锁（短暂退避吸收几百毫秒瞬时尾抖动，若仍被占用则立即返回 `LockBusy`）。
pub(crate) fn acquire_writer_lock(index_dir: &Path) -> Result<WriterLockGuard> {
    let lock_path = writer_lock_sibling_path(index_dir);
    let backoff_ms = [15u64, 30, 50, 80, 120];
    for (idx, delay_ms) in backoff_ms.iter().enumerate() {
        match file_lock::OsLockFile::try_acquire_nonblocking(&lock_path) {
            Ok(Some(inner)) => return Ok(WriterLockGuard { _inner: inner }),
            Ok(None) => {
                if idx < backoff_ms.len() {
                    std::thread::sleep(Duration::from_millis(*delay_ms));
                }
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| tr!("打开索引写入锁文件失败: {}", lock_path.display()));
            }
        }
    }
    match file_lock::OsLockFile::try_acquire_nonblocking(&lock_path) {
        Ok(Some(inner)) => Ok(WriterLockGuard { _inner: inner }),
        Ok(None) => Err(anyhow::Error::new(WriterLockBusyError {
            index_dir: index_dir.to_path_buf(),
        })),
        Err(err) => {
            Err(err).with_context(|| tr!("打开索引写入锁文件失败: {}", lock_path.display()))
        }
    }
}

/// 获取指定 `index_dir` 的元数据 RMW 排他锁（带超时阻塞等待，串行化 `load_meta -> 修改 -> save_meta`）。
pub(crate) fn acquire_meta_lock(index_dir: &Path) -> Result<MetaLockGuard> {
    let lock_path = meta_lock_sibling_path(index_dir);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut sleep_ms = 5u64;
    loop {
        match file_lock::OsLockFile::try_acquire_nonblocking(&lock_path) {
            Ok(Some(inner)) => return Ok(MetaLockGuard { _inner: inner }),
            Ok(None) => {
                if Instant::now() >= deadline {
                    bail!(tr!(
                        "等待索引元数据互斥锁超时: {}",
                        crate::display_path(&lock_path.to_string_lossy())
                    ));
                }
                std::thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms * 2).min(40);
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| tr!("打开索引元数据互斥锁文件失败: {}", lock_path.display()));
            }
        }
    }
}

/// 同目录临时文件 + `write_all` + `sync_all()` + 指数退避原子 `rename`（失败自动清理 `.tmp`）。
///
/// 统一供 `meta.json`、`ocr-queue.json` 与 `rules.json` 复用：崩溃发生在任意一行，
/// 磁盘上要么是旧版完整文件、要么是新版完整文件，绝不产生 0 字节或半截撕裂 JSON。
pub(crate) fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_file(path, bytes, true)
}

/// 同 [`atomic_write_file`]，但不等数据真正落到磁盘：进程崩溃后内容仍在（系统缓存里），
/// 只有断电或系统崩溃才可能丢。给写得很频繁、丢了也无妨的小文件用。
pub(crate) fn atomic_write_file_unsynced(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_file(path, bytes, false)
}

fn replace_file(path: &Path, bytes: &[u8], sync: bool) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse.json");
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    {
        let mut f = std::fs::File::create(&tmp)
            .with_context(|| tr!("创建原子写临时文件失败: {}", tmp.display()))?;
        f.write_all(bytes)
            .with_context(|| tr!("写入原子写临时文件失败: {}", tmp.display()))?;
        if sync {
            f.sync_all()
                .with_context(|| tr!("刷新原子写临时文件失败: {}", tmp.display()))?;
        }
    }

    let mut delay = Duration::from_millis(25);
    let mut last_err = None;
    for _ in 0..5 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AlreadyExists
                ) || matches!(err.raw_os_error(), Some(5 | 32)) =>
            {
                last_err = Some(err);
                std::thread::sleep(delay);
                delay *= 2;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(err).with_context(|| tr!("原子替换文件失败: {}", path.display()));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(last_err.expect("重试循环至少记录一次错误"))
        .with_context(|| tr!("原子替换文件失败: {}", path.display()))
}

pub(crate) fn save_meta(index_dir: &Path, meta: &IndexMeta) -> Result<()> {
    let path = meta_path(index_dir);
    let bytes = serde_json::to_vec_pretty(meta)?;
    atomic_write_file(&path, &bytes).context(crate::i18n::tr_str("原子替换索引元数据失败"))
}

pub(crate) fn is_safe_generation_id(gen_id: &str) -> bool {
    !gen_id.is_empty()
        && gen_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// 返回某个代际 ID 对应的 tantivy 索引目录（`<index_dir>/generations/<gen_id>`）。
pub(crate) fn generation_dir(index_dir: &Path, gen_id: &str) -> PathBuf {
    index_dir.join(GENERATIONS_SUBDIR).join(gen_id)
}

/// 校验 schema 版本并返回当前激活代际的实际 tantivy 目录：
/// - 若 `meta.active_generation` 有值，返回 `<index_dir>/generations/<gen_id>`；
/// - 若为 `None`（旧版平铺索引），返回 `index_dir` 本身。
pub fn active_tantivy_dir(index_dir: &Path) -> Result<PathBuf> {
    let meta = ensure_schema_version(index_dir)?;
    match meta.active_generation.as_deref() {
        Some(gen_id) => {
            if !is_safe_generation_id(gen_id) {
                bail!(tr!("索引元数据中的代际标识无效: \"{gen_id}\"，请重建索引"));
            }
            Ok(generation_dir(index_dir, gen_id))
        }
        None => Ok(index_dir.to_path_buf()),
    }
}

fn is_32_lower_hex(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// 判断 `<index_dir>` 根目录下的普通文件名是否属于旧版平铺布局遗留的已知 Tantivy 文件。
///
/// 严格采用白名单策略，绝不触碰任何子目录或用户误放入 `index_dir` 的非 Tantivy 文件（RED-IDX-08.3）。
fn is_known_flat_tantivy_file(name: &str) -> bool {
    if matches!(
        name,
        "meta.json" | ".managed.json" | ".tantivy-meta.lock" | ".tantivy-writer.lock"
    ) {
        return true;
    }
    let mut parts = name.split('.');
    let Some(stem) = parts.next() else {
        return false;
    };
    if !is_32_lower_hex(stem) {
        return false;
    }
    match (parts.next(), parts.next(), parts.next()) {
        (
            Some("idx" | "store" | "fast" | "fieldnorm" | "pos" | "term" | "del" | "hot"),
            None,
            _,
        ) => true,
        (Some(opstamp), Some("del"), None)
            if !opstamp.is_empty() && opstamp.bytes().all(|b| b.is_ascii_digit()) =>
        {
            true
        }
        _ => false,
    }
}

/// 清理已淘汰的旧索引代际和异常中断遗留的暂存目录（Issue #52）。
///
/// 安全不变量：
/// - 若 `index-meta.json` 存在但遇到共享锁/权限 I/O 错误或 JSON 损坏，不做任何删除，避免误删现役代际；
/// - 若 `index-meta.json` 尚未创建（`NotFound`，例如首次建索引中途中断）、处于旧版平铺态
///   （`active_generation == None`）或处于旧 `schema_version` 升级重建崩溃态，均允许清理
///   `<index_dir>/generations/gen-*` 中不等于 `active_generation` 的残留暂存代际；
/// - 永远跳过当前 `active_generation` 对应的目录；
/// - 仅当 `schema_version == SCHEMA_VERSION` 且已切换到代际布局（`active_generation.is_some()`）时，
///   才按严格白名单清理 `<index_dir>` 根目录下已知的旧版平铺 Tantivy 普通文件，**绝不递归删除**任何未知子目录或非 Tantivy 文件。
///
/// 返回本次成功移除的旧代际/旧平铺项数量。
pub fn cleanup_stale_generations(index_dir: &Path) -> usize {
    let path = meta_path(index_dir);
    let (active_gen, schema_matches): (Option<String>, bool) = match std::fs::read(&path) {
        Ok(bytes) => {
            let Ok(meta) = serde_json::from_slice::<IndexMeta>(&bytes) else {
                return 0;
            };
            if let Some(ref gen_id) = meta.active_generation
                && !is_safe_generation_id(gen_id)
            {
                return 0;
            }
            (
                meta.active_generation,
                meta.schema_version == SCHEMA_VERSION,
            )
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (None, false),
        Err(_) => return 0,
    };

    let mut removed = 0usize;
    let gens_root = index_dir.join(GENERATIONS_SUBDIR);
    if let Ok(entries) = std::fs::read_dir(&gens_root) {
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if active_gen.as_deref() == Some(name_str.as_ref()) {
                continue;
            }
            if !name_str.starts_with("gen-") || !is_safe_generation_id(&name_str) {
                continue;
            }
            let entry_path = entry.path();
            let res = if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                crate::indexer::remove_dir_all_retrying(&entry_path)
            } else {
                std::fs::remove_file(&entry_path)
            };
            match res {
                Ok(()) => removed += 1,
                Err(err) => {
                    crate::diag::log_warn(
                        "meta",
                        tr!(
                            "清理旧索引代际 {} 暂未成功（可能仍有读取句柄），稍后重试: {err}",
                            crate::display_path(&entry_path.to_string_lossy())
                        ),
                    );
                }
            }
        }
    }

    // 已切换至当前 schema 的代际布局时，仅按严格白名单清理旧版平铺遗留在 index_dir 根目录下的已知 Tantivy 普通文件。
    if schema_matches
        && active_gen.is_some()
        && let Ok(entries) = std::fs::read_dir(index_dir)
    {
        for entry in entries.filter_map(|e| e.ok()) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !is_known_flat_tantivy_file(name_str) {
                continue;
            }
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }

    removed
}

/// 读取当前磁盘元数据记录的 `active_generation`（供 USN 监听启动时记录代际基线）。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn active_generation_id(index_dir: &Path) -> Option<String> {
    load_meta(index_dir).ok().and_then(|m| m.active_generation)
}

/// 读出已注册的 USN 游标（里程碑 6，按卷）。纯粹是"能不能走快速追平"的
/// 优化信号，读不到就当没有——不返回 Err、不影响调用方的主流程（对照
/// `usn_cursors` 字段本身"可选优化信息"的定位）。
pub(crate) fn load_usn_cursors(index_dir: &Path) -> HashMap<VolumeKey, UsnCursor> {
    load_meta(index_dir)
        .map(|meta| meta.usn_cursors)
        .unwrap_or_default()
}

/// 更新单个卷的 USN 游标（持 `<stem>-meta.lock` RMW 互斥锁，其余字段原样保留）。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn save_usn_cursor(index_dir: &Path, volume: &VolumeKey, cursor: UsnCursor) {
    let _lock = match acquire_meta_lock(index_dir) {
        Ok(guard) => guard,
        Err(err) => {
            crate::diag::log_warn(
                "meta",
                tr!("持久化 USN 游标失败（获取元数据锁失败，{volume}）: {err:#}"),
            );
            return;
        }
    };
    let mut meta = match load_meta(index_dir) {
        Ok(meta) => meta,
        Err(err) => {
            crate::diag::log_warn(
                "meta",
                tr!("持久化 USN 游标失败（读不到索引元数据，{volume}）: {err:#}"),
            );
            return;
        }
    };
    meta.usn_cursors.insert(volume.clone(), cursor);
    if let Err(err) = save_meta(index_dir, &meta) {
        crate::diag::log_warn("meta", tr!("持久化 USN 游标失败（{volume}）: {err:#}"));
    }
}

/// 带代际校验的 USN 游标持久化：若当前磁盘 `meta.active_generation` 已不再等于监听启动时的
/// `expected_gen`（例如外部刚完成了全量切代），立即拒绝旧监听推进新代游标。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn save_usn_cursor_if_generation(
    index_dir: &Path,
    volume: &VolumeKey,
    cursor: UsnCursor,
    expected_gen: Option<&str>,
) -> bool {
    let _lock = match acquire_meta_lock(index_dir) {
        Ok(guard) => guard,
        Err(err) => {
            crate::diag::log_warn(
                "meta",
                tr!("持久化 USN 游标失败（获取元数据锁失败，{volume}）: {err:#}"),
            );
            return false;
        }
    };
    let mut meta = match load_meta(index_dir) {
        Ok(meta) => meta,
        Err(err) => {
            crate::diag::log_warn(
                "meta",
                tr!("持久化 USN 游标失败（读不到索引元数据，{volume}）: {err:#}"),
            );
            return false;
        }
    };
    if meta.active_generation.as_deref() != expected_gen {
        crate::diag::log_warn(
            "meta",
            tr!(
                "拒绝旧代际 USN 游标覆盖新代际（期望 {:?}，当前 {:?}，卷 {volume}）",
                expected_gen,
                meta.active_generation
            ),
        );
        return false;
    }
    meta.usn_cursors.insert(volume.clone(), cursor);
    if let Err(err) = save_meta(index_dir, &meta) {
        crate::diag::log_warn("meta", tr!("持久化 USN 游标失败（{volume}）: {err:#}"));
        return false;
    }
    true
}

/// 打开索引前校验 schema 版本。不匹配就报明确错误、提示重建，不静默兼容。
/// 校验通过时把 meta 返回给调用方复用（省一次读盘）。
pub(crate) fn ensure_schema_version(index_dir: &Path) -> Result<IndexMeta> {
    let meta = load_meta(index_dir)?;
    if meta.schema_version != SCHEMA_VERSION {
        bail!(tr!(
            "索引 schema 版本是 {}，当前程序需要 {}——字段定义已升级，请重建索引（在桌面端点「重建全部目录」，或运行 `dowse roots rebuild`，会保留全部已注册目录）。",
            meta.schema_version,
            SCHEMA_VERSION
        ));
    }
    Ok(meta)
}

/// 索引目录旁元数据文件的状态分类：区分"从未建过/需要重建"与"已有可用索引"，
/// 避免把读取 `meta.json` 时的瞬时 I/O 错误（如杀软短暂占锁）误判成"还没有索引"
/// 进而触发全量覆盖重建。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexMetaState {
    /// 元数据文件不存在（尚未建过索引）。
    Missing,
    /// 元数据解析失败或 schema 版本与当前程序不匹配，需要重建。
    NeedsRebuild,
    /// 元数据有效且 schema 版本匹配，返回当前已注册的根目录列表。
    Valid(Vec<PathBuf>),
}

/// 检查索引目录的元数据状态。
///
/// 仅在文件确实不存在时返回 [`IndexMetaState::Missing`]；遇到权限拒绝、共享冲突等
/// 其它 I/O 错误时返回 `Err`，让调用方中止并报错，绝不误走全量重建路径。
/// 同时校验 `active_generation` 合法性与对应的 Tantivy `meta.json` 实体存在，避免把
/// 代际目录被删空的半残索引误判为 `Valid`（RED-IDX-04）。
pub fn inspect_index_meta(index_dir: &Path) -> Result<IndexMetaState> {
    let path = meta_path(index_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(IndexMetaState::Missing);
        }
        Err(err) => {
            return Err(err).with_context(|| {
                tr!(
                    "读取索引元数据失败 {}（为避免覆盖已有索引，操作已中止）",
                    path.display()
                )
            });
        }
    };
    let Ok(meta) = serde_json::from_slice::<IndexMeta>(&bytes) else {
        return Ok(IndexMetaState::NeedsRebuild);
    };
    if meta.schema_version != SCHEMA_VERSION {
        return Ok(IndexMetaState::NeedsRebuild);
    }
    let tantivy_dir = match meta.active_generation.as_deref() {
        Some(gen_id) => {
            if !is_safe_generation_id(gen_id) {
                return Ok(IndexMetaState::NeedsRebuild);
            }
            generation_dir(index_dir, gen_id)
        }
        None => index_dir.to_path_buf(),
    };
    if !tantivy_dir.join("meta.json").is_file() {
        return Ok(IndexMetaState::NeedsRebuild);
    }
    Ok(IndexMetaState::Valid(meta.roots))
}

/// 从 `<stem>-meta.json` 只读提取历史已注册的 `roots` 列表（无视 `schema_version` 升级或代际目录缺失）。
///
/// 返回语义：
/// - 元数据文件不存在（`NotFound`）→ `Ok(None)`（全新索引）；
/// - 元数据文件可读且包含合法 `roots` 数组 → `Ok(Some(roots))`；
/// - 遇到文件共享锁冲突/权限错误或 JSON 损坏 → `Err(...)`（阻止调用方盲目按单根覆盖多根历史配置）。
pub fn recoverable_roots_from_meta(index_dir: &Path) -> Result<Option<Vec<PathBuf>>> {
    #[derive(Deserialize)]
    struct MinimalRootsMeta {
        roots: Vec<PathBuf>,
    }

    let path = meta_path(index_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| {
                tr!(
                    "读取索引元数据失败 {}（为避免覆盖已有根目录配置，操作已中止）",
                    path.display()
                )
            });
        }
    };
    let parsed: MinimalRootsMeta = serde_json::from_slice(&bytes)
        .with_context(|| tr!("索引元数据 JSON 损坏或缺少 roots 字段: {}", path.display()))?;
    Ok(Some(parsed.roots))
}

/// 从元数据里恢复出来的一个根。
pub(crate) struct RecoverableRoot {
    pub path: PathBuf,
    pub opts: RootOptions,
    pub volume: Option<String>,
}

/// 同 [`recoverable_roots_from_meta`]，并带回各根的独立策略和卷标识；元数据不存在时返回空列表。
pub(crate) fn recoverable_roots_with_options(index_dir: &Path) -> Result<Vec<RecoverableRoot>> {
    #[derive(Deserialize)]
    struct MinimalOptionsMeta {
        #[serde(default)]
        root_options: HashMap<String, RootOptions>,
        #[serde(default)]
        root_volumes: HashMap<String, String>,
    }

    let Some(roots) = recoverable_roots_from_meta(index_dir)? else {
        return Ok(Vec::new());
    };
    let path = meta_path(index_dir);
    let bytes =
        std::fs::read(&path).with_context(|| tr!("读取索引元数据失败 {}", path.display()))?;
    let parsed: MinimalOptionsMeta = serde_json::from_slice(&bytes)
        .with_context(|| tr!("索引元数据里的根目录策略已损坏: {}", path.display()))?;
    Ok(roots
        .into_iter()
        .map(|root| {
            let opts = parsed
                .root_options
                .iter()
                .find(|(key, _)| same_root_path(Path::new(key), &root))
                .map(|(_, opts)| *opts)
                .unwrap_or_default();
            RecoverableRoot {
                volume: parsed.root_volumes.get(&normalize_path_key(&root)).cloned(),
                path: root,
                opts,
            }
        })
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NormalizedRootKind {
    Drive(char),
    Unc,
    PosixRoot,
    Relative,
}

fn parse_normalized_path(raw: &str) -> (NormalizedRootKind, Vec<String>, Vec<String>) {
    let (root_kind, rest) = if let Some(after_verbatim) = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
    {
        if after_verbatim.len() >= 4
            && after_verbatim.is_char_boundary(4)
            && (after_verbatim[..4].eq_ignore_ascii_case("UNC\\")
                || after_verbatim[..4].eq_ignore_ascii_case("UNC/"))
        {
            (NormalizedRootKind::Unc, &after_verbatim[4..])
        } else if after_verbatim.len() >= 2
            && after_verbatim.as_bytes()[0].is_ascii_alphabetic()
            && after_verbatim.as_bytes()[1] == b':'
        {
            (
                NormalizedRootKind::Drive(
                    (after_verbatim.as_bytes()[0] as char).to_ascii_lowercase(),
                ),
                &after_verbatim[2..],
            )
        } else {
            (NormalizedRootKind::Relative, after_verbatim)
        }
    } else if raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':'
    {
        (
            NormalizedRootKind::Drive((raw.as_bytes()[0] as char).to_ascii_lowercase()),
            &raw[2..],
        )
    } else if let Some(after_unc) = raw.strip_prefix(r"\\").or_else(|| raw.strip_prefix("//")) {
        (NormalizedRootKind::Unc, after_unc)
    } else if let Some(after_root) = raw.strip_prefix('/').or_else(|| raw.strip_prefix('\\')) {
        (NormalizedRootKind::PosixRoot, after_root)
    } else {
        (NormalizedRootKind::Relative, raw)
    };

    let mut folded = Vec::new();
    let mut raw_comps = Vec::new();
    for seg in rest.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let min_keep = if root_kind == NormalizedRootKind::Unc {
                2
            } else {
                0
            };
            if folded.len() > min_keep {
                folded.pop();
                raw_comps.pop();
            }
            continue;
        }
        #[cfg(windows)]
        let comp = seg.to_lowercase();
        #[cfg(not(windows))]
        let comp = seg.to_string();
        folded.push(comp);
        raw_comps.push(seg.to_string());
    }
    (root_kind, folded, raw_comps)
}

pub(crate) fn lexical_is_same_or_inside(child: &Path, root: &Path) -> bool {
    let (c_kind, c_comps, _) = parse_normalized_path(&child.to_string_lossy());
    let (r_kind, r_comps, _) = parse_normalized_path(&root.to_string_lossy());
    c_kind == r_kind && c_comps.len() >= r_comps.len() && c_comps[..r_comps.len()] == r_comps[..]
}

pub(crate) fn lexical_same_path(a: &Path, b: &Path) -> bool {
    let (a_kind, a_comps, _) = parse_normalized_path(&a.to_string_lossy());
    let (b_kind, b_comps, _) = parse_normalized_path(&b.to_string_lossy());
    a_kind == b_kind && a_comps == b_comps
}

/// 判断两条路径在归一后是否指向同一本地文件或目录：
/// 先走零 I/O 的字面规范化比对（剥除 `\\?\`、统一分隔符、Windows 大小写折叠）；
/// 仅在 Windows 下字面不等、任一侧包含 `~`（疑似 8.3 短文件名，如 `RUNNER~1` vs `runneradmin`）
/// 且两侧均非远程 UNC 路径时，回退 `best_effort_normalize` 展开后比对。
pub(crate) fn path_is_same(a: &Path, b: &Path) -> bool {
    if lexical_same_path(a, b) {
        return true;
    }
    if cfg!(windows) {
        let a_raw = a.to_string_lossy();
        let b_raw = b.to_string_lossy();
        if (a_raw.contains('~') || b_raw.contains('~'))
            && !matches!(parse_normalized_path(&a_raw).0, NormalizedRootKind::Unc)
            && !matches!(parse_normalized_path(&b_raw).0, NormalizedRootKind::Unc)
        {
            let a_norm = best_effort_normalize(a);
            let b_norm = best_effort_normalize(b);
            return lexical_same_path(&a_norm, &b_norm);
        }
    }
    false
}

/// 生成本地存储目录的单例规范化键：正常无 `~` 路径零 I/O；Windows 下若含 `~`（且非 UNC）先展开 8.3 短名。
pub(crate) fn normalize_local_storage_key(path: &Path) -> String {
    if cfg!(windows) {
        let raw = path.to_string_lossy();
        if raw.contains('~') && !matches!(parse_normalized_path(&raw).0, NormalizedRootKind::Unc) {
            let expanded = best_effort_normalize(path);
            return normalize_path_key(&expanded);
        }
    }
    normalize_path_key(path)
}

/// 生成用于内存映射表去重比对的统一规范化路径键（剥离 `\\?\` / `\\?\UNC\`，统一反斜杠，Windows 下转小写）。
pub(crate) fn normalize_path_key(path: &Path) -> String {
    let (kind, comps, _) = parse_normalized_path(&path.to_string_lossy());
    match kind {
        NormalizedRootKind::Drive(d) => {
            if comps.is_empty() {
                format!(r"{d}:\")
            } else {
                format!(r"{d}:\{}", comps.join(r"\"))
            }
        }
        NormalizedRootKind::Unc => format!(r"\\{}", comps.join(r"\")),
        NormalizedRootKind::PosixRoot => format!("/{}", comps.join("/")),
        NormalizedRootKind::Relative => comps.join(r"\"),
    }
}

/// 判断 `child` 是否等于 `root` 或严格位于 `root` 目录组件边界内部。
///
/// 统一剥离 `\\?\` / `\\?\UNC\`，将 `/` 与 `\` 对齐，Windows 下按 `to_lowercase()`
/// 逐路径组件比较（`D:\foo` 绝不误匹配 `D:\foobar`，且 `\\?\D:\Work\myapp\a.rs` 匹配 `D:\work\MyApp`）；
/// 仅在路径含 `~`（疑似 Windows 8.3 短名）且字面未命中时才回退磁盘展开，离线盘零 I/O 阻塞。
pub fn path_is_same_or_inside(child: &Path, root: &Path) -> bool {
    if lexical_is_same_or_inside(child, root) {
        return true;
    }
    if cfg!(windows)
        && (child.to_string_lossy().contains('~') || root.to_string_lossy().contains('~'))
    {
        let child_norm = best_effort_normalize(child);
        let root_norm = best_effort_normalize(root);
        return lexical_is_same_or_inside(&child_norm, &root_norm);
    }
    false
}

/// 若 `path` 等于或位于 `root` 内部，返回从 `root` 往下的相对路径组件序列（保留原始大小写）。
pub(crate) fn relative_components_inside(path: &Path, root: &Path) -> Option<Vec<String>> {
    let (p_kind, p_comps, p_raw) = parse_normalized_path(&path.to_string_lossy());
    let (r_kind, r_comps, _) = parse_normalized_path(&root.to_string_lossy());
    if p_kind == r_kind && p_comps.len() >= r_comps.len() && p_comps[..r_comps.len()] == r_comps[..]
    {
        return Some(p_raw[r_comps.len()..].to_vec());
    }
    if cfg!(windows)
        && (path.to_string_lossy().contains('~') || root.to_string_lossy().contains('~'))
    {
        let p_norm = best_effort_normalize(path);
        let r_norm = best_effort_normalize(root);
        let (pn_kind, pn_comps, pn_raw) = parse_normalized_path(&p_norm.to_string_lossy());
        let (rn_kind, rn_comps, _) = parse_normalized_path(&r_norm.to_string_lossy());
        if pn_kind == rn_kind
            && pn_comps.len() >= rn_comps.len()
            && pn_comps[..rn_comps.len()] == rn_comps[..]
        {
            return Some(pn_raw[rn_comps.len()..].to_vec());
        }
    }
    None
}

/// 判断两个根目录路径在归一后是否指向同一个目录。
///
/// 两端统一先走 `best_effort_normalize`（展开 Windows 8.3 短名、剥除 `\\?\`
/// 扩展前缀），Windows 下再按 `to_lowercase()` 组件级比对，避免 `D:\Docs` 与 `\\?\d:\docs`
/// 被误判成两个不同根目录。
pub fn same_root_path(a: &Path, b: &Path) -> bool {
    if lexical_same_path(a, b) {
        return true;
    }
    let norm_a = best_effort_normalize(a);
    let norm_b = best_effort_normalize(b);
    lexical_same_path(&norm_a, &norm_b)
}

/// 已注册的索引根目录列表，供启动对账和文件监听使用。
/// 顺带校验 schema 版本——版本不对时直接报错，不返回一份不可信的根列表。
pub fn registered_roots(index_dir: &Path) -> Result<Vec<PathBuf>> {
    Ok(ensure_schema_version(index_dir)?.roots)
}

/// 对一条路径做尽力而为的归一，把它拉到一种稳定拼法，供嵌套前缀比较使用：
/// 1. 先直接 `canonicalize()`——路径在磁盘上存在时这一步就把短文件名（8.3）
///    展开成长名、并加上扩展长度前缀。
/// 2. 路径还不存在（如指向一个尚未创建的子目录）时 `canonicalize()` 会失败，
///    退而求其次：沿祖先向上找到最深的那个真实存在的目录 canonicalize，再把
///    剩下不存在的那截路径拼回去。
/// 3. 连祖先都解析不了就保留原样，不报错。
/// 4. 最后统一剥掉 `\\?\`/`\\?\UNC\` 前缀（见 [`crate::display_path`]），跟
///    其余比较口径对齐。
///
/// 存在的意义：Windows 短文件名在部分账户/机器上会让同一目录的原始路径和
/// canonicalize 结果分属两种拼法（如 `RUNNERA~1` 对 `runneradmin`）。已有根
/// 往往落在磁盘上（能直接展开成长名），而候选可能指向一个还不存在的子目录
/// （`canonicalize` 直接失败、只能保留短名），两侧拼法一错位，纯前缀比较就
/// 漏判真实存在的嵌套。给两侧都跑同一套归一，才能把它们拉到同一种拼法再比。
pub(crate) fn best_effort_normalize(path: &Path) -> PathBuf {
    let resolved = path.canonicalize().unwrap_or_else(|_| {
        for ancestor in path.ancestors() {
            if let (Ok(base), Ok(rest)) = (ancestor.canonicalize(), path.strip_prefix(ancestor)) {
                return base.join(rest);
            }
        }
        path.to_path_buf()
    });
    PathBuf::from(crate::display_path(&resolved.to_string_lossy()))
}

/// 校验候选根跟已有根之间不存在嵌套关系（含双向：候选是某个已有根的子目录，
/// 或者候选是某个已有根的父目录），也拒绝跟已有根完全相同的重复添加。
/// 嵌套会让 `delete_tree` 的前缀圈选删除和对账的孤儿清理语义变成泥潭
/// （删 B 会连带删掉嵌在它里面的 A、反之亦然），产品上也没有正当需求
/// （设计文档"核心操作语义"一节）。
///
/// 不同调用路径传入的根写法本身不统一：全量重建（`finish_rebuild`）存的是
/// 未经 canonicalize 的原始路径，`add_root`/`append_root` 存的是 canonicalize
/// 过的路径；候选还可能指向一个磁盘上尚不存在的子目录。直接按原始字符串比较，
/// 会因为扩展长度前缀（`\\?\`/`\\?\UNC\`）带不带、Windows 短文件名（8.3）
/// 展没展开（如 `RUNNERA~1` 对 `runneradmin`）这类拼法差异，漏判真实存在的
/// 嵌套。这里对 `candidate` 和每一个 `existing` 都跑同一套 `best_effort_normalize`，
/// 把两侧拉到同一种拼法再比较；报错文案仍然用 `root`/`candidate` 的原始值，
/// 不把内部的归一形态暴露给用户。
pub fn assert_no_root_nesting(existing: &[PathBuf], candidate: &Path) -> Result<()> {
    let candidate_norm = best_effort_normalize(candidate);
    for root in existing {
        let root_norm = best_effort_normalize(root);
        if lexical_same_path(&root_norm, &candidate_norm) {
            bail!(tr!(
                "目录 {} 已经是索引根，不用重复添加",
                candidate.display()
            ));
        }
        if lexical_is_same_or_inside(&candidate_norm, &root_norm) {
            bail!(tr!(
                "目录 {} 是已有根 {} 的子目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            ));
        }
        if lexical_is_same_or_inside(&root_norm, &candidate_norm) {
            bail!(tr!(
                "目录 {} 是已有根 {} 的父目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            ));
        }
    }
    Ok(())
}

/// 把一个新根追加进 meta.json 的 roots 列表（若 `same_root_path` 命中已有根如目录改了大小写，
/// 则原地刷新为最新规范化路径），其余字段（schema_version/usn_cursors）原样保留。
pub(crate) fn append_root(index_dir: &Path, root: &Path) -> Result<()> {
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = load_meta(index_dir)?;
    assert_no_root_nesting_allow_exact(&meta.roots, root)?;
    if let Some(existing_slot) = meta.roots.iter_mut().find(|r| same_root_path(r, root)) {
        *existing_slot = root.to_path_buf();
        let prev_opts = meta.options_for_root(root);
        meta.set_options_for_root(root, prev_opts);
    } else {
        meta.roots.push(root.to_path_buf());
    }
    meta.set_volume_of_root(root, crate::volume::volume_id(root));
    save_meta(index_dir, &meta)
}

/// 给还没有卷标识的根补上标识（旧版本建的索引）。已有标识的一律不动：标识对不上说明
/// 换了盘，不能悄悄认下来。
pub(crate) fn remember_volumes(index_dir: &Path, roots: &[PathBuf]) -> Result<()> {
    let unknown = |meta: &IndexMeta| -> Vec<PathBuf> {
        meta.roots
            .iter()
            .filter(|r| meta.volume_of_root(r).is_none())
            .filter(|r| roots.iter().any(|root| lexical_same_path(root, r)))
            .cloned()
            .collect()
    };
    if unknown(&load_meta(index_dir)?).is_empty() {
        return Ok(());
    }
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = load_meta(index_dir)?;
    let mut changed = false;
    for root in unknown(&meta) {
        if let Some(id) = crate::volume::volume_id(&root) {
            meta.set_volume_of_root(&root, Some(id));
            changed = true;
        }
    }
    if changed {
        save_meta(index_dir, &meta)?;
    }
    Ok(())
}

/// 候选根是否已经**精确**注册过（按 [`same_root_path`] 归一后跟某个已有根相等）。
pub(crate) fn is_root_registered(existing: &[PathBuf], candidate: &Path) -> bool {
    existing.iter().any(|r| same_root_path(r, candidate))
}

/// 同 [`assert_no_root_nesting`]，但**允许**候选跟某个已有根完全相同——增量补扫
/// 单个根的幂等入口要求"重复补扫一个已注册的根"放行，只挡住真正的父子嵌套。
pub(crate) fn assert_no_root_nesting_allow_exact(
    existing: &[PathBuf],
    candidate: &Path,
) -> Result<()> {
    let candidate_norm = best_effort_normalize(candidate);
    for root in existing {
        let root_norm = best_effort_normalize(root);
        if lexical_same_path(&root_norm, &candidate_norm) {
            // 精确重复（含大小写变更重扫）：放行，交给上层做幂等重扫与原地路径刷新。
            continue;
        }
        if lexical_is_same_or_inside(&candidate_norm, &root_norm) {
            bail!(tr!(
                "目录 {} 是已有根 {} 的子目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            ));
        }
        if lexical_is_same_or_inside(&root_norm, &candidate_norm) {
            bail!(tr!(
                "目录 {} 是已有根 {} 的父目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            ));
        }
    }
    Ok(())
}

/// 增量补扫单个新根（`roots::index_root_incremental` / `rebuild_root`）收尾时的一次性 meta 落盘：
/// 确保新根在 roots 里（若已注册则原地刷新为最新规范化路径，消除目录改大小写残留旧名），
/// 并为它所在的卷补上 USN 游标基线，同时可选地更新该根的 [`RootOptions`]。
pub(crate) fn register_root_with_cursors_and_options(
    index_dir: &Path,
    root: &Path,
    usn_cursors: HashMap<VolumeKey, UsnCursor>,
    opts: Option<RootOptions>,
) -> Result<()> {
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = load_meta(index_dir)?;
    let mut already_registered = false;
    if let Some(existing_slot) = meta.roots.iter_mut().find(|r| same_root_path(r, root)) {
        *existing_slot = root.to_path_buf();
        already_registered = true;
    } else {
        meta.roots.push(root.to_path_buf());
    }
    if let Some(opts) = opts {
        if already_registered {
            // 补扫只增不删，按新策略不该再收录的旧文件要靠对账清理。
            meta.change_options_for_root(index_dir, root, opts);
        } else {
            meta.set_options_for_root(root, opts);
        }
    } else {
        let prev_opts = meta.options_for_root(root);
        meta.set_options_for_root(root, prev_opts);
    }
    meta.set_volume_of_root(root, crate::volume::volume_id(root));
    for (vol, cursor) in usn_cursors {
        meta.usn_cursors.entry(vol).or_insert(cursor);
    }
    save_meta(index_dir, &meta)
}

/// 读取指定已注册根目录的独立策略；索引未初始化或未单独配置时返回默认态。
pub fn root_options_for(index_dir: &Path, root: &Path) -> Result<RootOptions> {
    let meta = ensure_schema_version(index_dir)?;
    Ok(meta.options_for_root(root))
}

/// 批量读取索引内所有已注册根目录各自对应的独立策略。
pub fn all_root_options(index_dir: &Path) -> Result<HashMap<PathBuf, RootOptions>> {
    let meta = ensure_schema_version(index_dir)?;
    let mut out = HashMap::with_capacity(meta.roots.len());
    for root in &meta.roots {
        let opts = meta.options_for_root(root);
        out.insert(root.clone(), opts);
    }
    Ok(out)
}

/// 为已注册的根目录更新独立策略（`.gitignore` / OCR 开关）并持元数据互斥锁原子落盘至 `meta.json`。
///
/// 存量文件不会立刻变化：调用方可以接着跑 [`crate::reconcile`]，否则下次启动监听时自动补一次。
pub fn set_root_options(index_dir: &Path, root: &Path, opts: RootOptions) -> Result<()> {
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = ensure_schema_version(index_dir)?;
    let Some(matched) = meta.roots.iter().find(|r| same_root_path(r, root)).cloned() else {
        bail!(tr!("目录 {} 不是已注册的索引根", root.display()));
    };
    meta.change_options_for_root(index_dir, &matched, opts);
    save_meta(index_dir, &meta)
}

/// 这个根改过策略之后还没有完整对账过。
pub(crate) fn needs_resync(index_dir: &Path, root: &Path) -> bool {
    load_meta(index_dir).is_ok_and(|meta| meta.needs_resync(root))
}

/// 按 `opts` 完整对账成功后划掉标记；对账期间策略又变了就留着。
pub(crate) fn finish_resync(index_dir: &Path, root: &Path, opts: RootOptions) -> Result<()> {
    if !needs_resync(index_dir, root) {
        return Ok(());
    }
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = load_meta(index_dir)?;
    if meta.options_for_root(root) == opts {
        meta.resync_roots.retain(|r| !same_root_path(r, root));
        save_meta(index_dir, &meta)?;
    }
    Ok(())
}

/// 根目录换了路径（盘符变了）：路径、策略、卷标识和待补的完整对账一起改过去。
pub(crate) fn move_roots(index_dir: &Path, moves: &[crate::drives::RootMove]) -> Result<()> {
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = load_meta(index_dir)?;
    // 先全部取出再写回：两个盘互换盘符时，新旧路径会重叠。
    let mut moved = Vec::new();
    for (slot, root) in meta.roots.iter().enumerate() {
        if let Some(m) = moves.iter().find(|m| m.from == *root) {
            let volume = meta.volume_of_root(root).map(str::to_string);
            moved.push((slot, m, meta.options_for_root(root), volume));
        }
    }
    for (_, m, _, _) in &moved {
        meta.set_options_for_root(&m.from, RootOptions::default());
        meta.set_volume_of_root(&m.from, None);
    }
    for (slot, m, opts, volume) in moved {
        meta.roots[slot] = m.to.clone();
        meta.set_options_for_root(&m.to, opts);
        meta.set_volume_of_root(&m.to, volume);
    }
    for root in &mut meta.resync_roots {
        if let Some(m) = moves.iter().find(|m| same_root_path(&m.from, root)) {
            root.clone_from(&m.to);
        }
    }
    save_meta(index_dir, &meta)
}

/// 把一个根从 meta.json 的 roots 列表里移除，其余字段原样保留。不存在的根直接报错。
pub(crate) fn remove_root_from_meta(index_dir: &Path, root: &Path) -> Result<()> {
    let _lock = acquire_meta_lock(index_dir)?;
    let mut meta = load_meta(index_dir)?;
    let before = meta.roots.len();
    meta.roots.retain(|r| !same_root_path(r, root));
    if meta.roots.len() == before {
        bail!(tr!("目录 {} 不是已注册的索引根", root.display()));
    }
    meta.root_options
        .retain(|k, _| !same_root_path(Path::new(k), root));
    meta.resync_roots.retain(|r| !same_root_path(r, root));
    let kept: std::collections::HashSet<String> =
        meta.roots.iter().map(|r| normalize_path_key(r)).collect();
    meta.root_volumes.retain(|k, _| kept.contains(k));
    save_meta(index_dir, &meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuild_writes_meta_with_current_version_and_root() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;

        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let meta = load_meta(index_dir.path())?;
        assert_eq!(meta.schema_version, SCHEMA_VERSION);
        assert_eq!(meta.roots, vec![target_dir.path().canonicalize()?]);

        // registered_roots 是对外读根列表的入口，应给出同样的结果
        assert_eq!(registered_roots(index_dir.path())?, meta.roots);
        Ok(())
    }

    #[test]
    fn open_index_with_mismatched_schema_version_errors() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        // 手动把 meta.json 改成一个未来的版本号，模拟字段定义升级过、索引没重建
        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION + 1,
                roots: vec![target_dir.path().to_path_buf()],
                usn_cursors: HashMap::new(),
                active_generation: None,
                root_options: HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;

        let err = match crate::Searcher::open(index_dir.path()) {
            Ok(_) => panic!("版本不匹配时打开索引应当报错，而不是静默兼容"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("重建"),
            "错误信息应提示用户重建索引，实际: {err}"
        );
        Ok(())
    }

    /// 中文输入即搜把 schema 升到 v6（新增逐字位置字段）。用上一版 v5 建的旧索引
    /// 打开时必须报错、并明确引导重建，不能拿缺字段的旧布局硬搜出不可靠结果。
    #[test]
    fn opening_previous_schema_version_index_errors_with_rebuild_hint() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        // 把 meta 改回上一版版本号，模拟"程序升级了、索引还是旧的"。
        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION - 1,
                roots: vec![target_dir.path().to_path_buf()],
                usn_cursors: HashMap::new(),
                active_generation: None,
                root_options: HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;

        // Searcher 不实现 Debug，用 match 取错误（不能用 expect_err）。
        let err = match crate::Searcher::open(index_dir.path()) {
            Ok(_) => panic!("旧 schema 版本打开索引应报错"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("重建"),
            "错误信息应引导用户重建索引，实际: {err}"
        );
        Ok(())
    }

    #[test]
    fn open_index_without_meta_errors() -> Result<()> {
        // 里程碑 1 建的旧索引没有 meta.json：打开时应报错提示重建，而不是当好索引用。
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        // 删掉 meta.json 模拟旧版本索引
        std::fs::remove_file(meta_path(index_dir.path()))?;

        assert!(crate::Searcher::open(index_dir.path()).is_err());
        Ok(())
    }

    /// 旧版 meta.json（里程碑 6 之前写的，没有 usn_cursors 字段）应该照常解析
    /// 成功，`usn_cursors` 静默补成空表——不能因为字段升级就让老索引读不动。
    #[test]
    fn meta_without_usn_cursors_field_deserializes_with_empty_default() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let path = meta_path(index_dir.path());
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, r#"{"schema_version":3,"roots":["C:\\watch"]}"#)?;

        let meta = load_meta(index_dir.path())?;
        assert!(meta.usn_cursors.is_empty());
        Ok(())
    }

    #[test]
    fn save_and_load_usn_cursor_round_trips() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let cursor = UsnCursor {
            journal_id: 12345,
            next_usn: 6789,
        };
        save_usn_cursor(index_dir.path(), &"C:".to_string(), cursor);

        let cursors = load_usn_cursors(index_dir.path());
        assert_eq!(cursors.get("C:"), Some(&cursor));

        // roots/schema_version 不应该被这次更新动到
        let meta = load_meta(index_dir.path())?;
        assert_eq!(meta.schema_version, SCHEMA_VERSION);
        assert_eq!(meta.roots, vec![target_dir.path().canonicalize()?]);
        Ok(())
    }

    #[test]
    fn only_effective_option_changes_ask_for_a_resync() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        std::fs::write(root.join("a.md"), "a")?;
        crate::rebuild_index(index_dir.path(), &root)?;
        let set = |respect_gitignore, ocr_enabled| {
            let opts = RootOptions {
                respect_gitignore,
                ocr_enabled,
                ..Default::default()
            };
            set_root_options(index_dir.path(), &root, opts).map(|()| opts)
        };

        // 把默认值写明不改变收录结果。
        set(Some(true), Some(true))?;
        assert!(!needs_resync(index_dir.path(), &root));

        let gitignore_off = set(Some(false), Some(true))?;
        assert!(needs_resync(index_dir.path(), &root));

        // 对账期间策略又变了：这次对账用的是旧策略，标记要留着。
        let ocr_off = set(Some(false), Some(false))?;
        finish_resync(index_dir.path(), &root, gitignore_off)?;
        assert!(needs_resync(index_dir.path(), &root));
        finish_resync(index_dir.path(), &root, ocr_off)?;
        assert!(!needs_resync(index_dir.path(), &root));
        Ok(())
    }

    #[test]
    fn load_usn_cursors_on_missing_index_returns_empty_not_error() {
        let index_dir = tempfile::tempdir().unwrap();
        // 从没建过索引：不应该 panic，也不应该把错误传染给调用方。
        assert!(load_usn_cursors(index_dir.path()).is_empty());
    }

    #[test]
    fn nesting_rejects_child_and_parent_both_directions() {
        let existing = vec![PathBuf::from(r"C:\docs\project")];

        let child = PathBuf::from(r"C:\docs\project\sub");
        assert!(
            assert_no_root_nesting(&existing, &child).is_err(),
            "候选是已有根的子目录应该被拒绝"
        );

        let parent = PathBuf::from(r"C:\docs");
        assert!(
            assert_no_root_nesting(&existing, &parent).is_err(),
            "候选是已有根的父目录应该被拒绝"
        );

        let duplicate = PathBuf::from(r"C:\docs\project");
        assert!(
            assert_no_root_nesting(&existing, &duplicate).is_err(),
            "跟已有根完全相同应该被拒绝"
        );

        let sibling = PathBuf::from(r"C:\docs\other");
        assert!(
            assert_no_root_nesting(&existing, &sibling).is_ok(),
            "兄弟目录不该被误判为嵌套"
        );
    }

    /// 一边带 `\\?\` 扩展长度前缀、一边不带的同一个目录也应该判定为嵌套——
    /// `canonicalize()` 会加这个前缀，托盘"更改索引文件夹"目前不会，两条
    /// 路径产出的根写法不一致，嵌套校验不能因为这个漏判。
    #[test]
    fn nesting_check_normalizes_extended_length_prefix() {
        let existing = vec![PathBuf::from(r"\\?\C:\docs\project")];
        let child = PathBuf::from(r"C:\docs\project\sub");
        assert!(assert_no_root_nesting(&existing, &child).is_err());
    }

    /// `assert_no_root_nesting_allow_exact` 放行精确重复（幂等重扫要用），但仍挡住
    /// 真正的父子嵌套——跟 `assert_no_root_nesting` 只差"重复该不该报错"这一点。
    #[test]
    fn allow_exact_nesting_permits_duplicate_but_blocks_parent_child() {
        let existing = vec![PathBuf::from(r"C:\docs\project")];

        let duplicate = PathBuf::from(r"C:\docs\project");
        assert!(
            assert_no_root_nesting_allow_exact(&existing, &duplicate).is_ok(),
            "跟已有根完全相同应该放行（幂等重扫）"
        );
        assert!(is_root_registered(&existing, &duplicate));

        let child = PathBuf::from(r"C:\docs\project\sub");
        assert!(
            assert_no_root_nesting_allow_exact(&existing, &child).is_err(),
            "子目录仍应被拒绝"
        );
        let parent = PathBuf::from(r"C:\docs");
        assert!(
            assert_no_root_nesting_allow_exact(&existing, &parent).is_err(),
            "父目录仍应被拒绝"
        );

        let sibling = PathBuf::from(r"C:\docs\other");
        assert!(assert_no_root_nesting_allow_exact(&existing, &sibling).is_ok());
        assert!(!is_root_registered(&existing, &sibling));
    }

    #[test]
    fn append_and_remove_root_round_trip() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let second = tempfile::Builder::new().prefix("dowse-test2-").tempdir()?;
        append_root(index_dir.path(), second.path())?;

        let meta = load_meta(index_dir.path())?;
        assert_eq!(
            meta.roots,
            vec![
                target_dir.path().canonicalize()?,
                second.path().to_path_buf()
            ],
            "追加根不应该动到已有的根"
        );

        remove_root_from_meta(index_dir.path(), target_dir.path())?;
        let meta = load_meta(index_dir.path())?;
        assert_eq!(
            meta.roots,
            vec![second.path().to_path_buf()],
            "移除根不应该动到剩下的根"
        );
        Ok(())
    }

    #[test]
    fn append_root_rejects_nested_candidate() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let nested = target_dir.path().join("sub");
        let err = append_root(index_dir.path(), &nested)
            .expect_err("子目录应该被拒绝，且不应该写入 meta");

        assert!(err.to_string().contains("嵌套"));
        let meta = load_meta(index_dir.path())?;
        assert_eq!(
            meta.roots,
            vec![target_dir.path().canonicalize()?],
            "校验失败时不应该污染已有的 roots"
        );
        Ok(())
    }

    #[test]
    fn remove_root_from_meta_errors_on_unregistered_root() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let unrelated = tempfile::tempdir()?;
        assert!(remove_root_from_meta(index_dir.path(), unrelated.path()).is_err());
        Ok(())
    }

    #[test]
    fn inspect_index_meta_distinguishes_missing_needs_rebuild_and_valid() -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        assert_eq!(
            inspect_index_meta(index_dir.path())?,
            IndexMetaState::Missing
        );

        let target_dir = tempfile::Builder::new().prefix("dowse-test-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        assert_eq!(
            inspect_index_meta(index_dir.path())?,
            IndexMetaState::Valid(vec![target_dir.path().canonicalize()?])
        );

        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION - 1,
                roots: vec![target_dir.path().to_path_buf()],
                usn_cursors: HashMap::new(),
                active_generation: None,
                root_options: HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;
        assert_eq!(
            inspect_index_meta(index_dir.path())?,
            IndexMetaState::NeedsRebuild
        );

        std::fs::write(meta_path(index_dir.path()), b"{not json")?;
        assert_eq!(
            inspect_index_meta(index_dir.path())?,
            IndexMetaState::NeedsRebuild
        );
        Ok(())
    }

    #[test]
    fn same_root_path_matches_extended_prefix_and_canonical_form() -> Result<()> {
        let dir = tempfile::Builder::new().prefix("dowse-same-").tempdir()?;
        let canonical = dir.path().canonicalize()?;
        let displayed = PathBuf::from(crate::display_path(&canonical.to_string_lossy()));
        assert!(same_root_path(&canonical, &displayed));
        let other = tempfile::Builder::new().prefix("dowse-other-").tempdir()?;
        assert!(!same_root_path(&canonical, other.path()));
        Ok(())
    }

    #[test]
    fn inspect_meta_validates_generation_entity_and_recoverable_roots_extracts_across_versions()
    -> Result<()> {
        let index_dir = tempfile::tempdir()?;
        assert_eq!(recoverable_roots_from_meta(index_dir.path())?, None);

        let target_dir = tempfile::Builder::new()
            .prefix("dowse-rec-meta-")
            .tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let canonical_root = target_dir.path().canonicalize()?;

        // 1) 删除激活代际目录的 tantivy meta.json：inspect_index_meta 必须报 NeedsRebuild，
        //    但 recoverable_roots_from_meta 仍可取回历史根列表供多根自愈重建。
        let active_dir = active_tantivy_dir(index_dir.path())?;
        std::fs::remove_file(active_dir.join("meta.json"))?;
        assert_eq!(
            inspect_index_meta(index_dir.path())?,
            IndexMetaState::NeedsRebuild
        );
        assert_eq!(
            recoverable_roots_from_meta(index_dir.path())?,
            Some(vec![canonical_root.clone()])
        );

        // 2) 非法代际 ID（如含路径穿越）：inspect_index_meta 必须报 NeedsRebuild。
        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION,
                roots: vec![canonical_root.clone()],
                usn_cursors: HashMap::new(),
                active_generation: Some("../escape".to_string()),
                root_options: HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;
        assert_eq!(
            inspect_index_meta(index_dir.path())?,
            IndexMetaState::NeedsRebuild
        );

        // 3) 旧 schema_version：recoverable_roots_from_meta 仍能提取多根列表。
        let second_root = PathBuf::from(r"D:\ArchiveDocs");
        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION - 1,
                roots: vec![canonical_root.clone(), second_root.clone()],
                usn_cursors: HashMap::new(),
                active_generation: None,
                root_options: HashMap::new(),
                resync_roots: Vec::new(),
                root_volumes: Default::default(),
            },
        )?;
        assert_eq!(
            recoverable_roots_from_meta(index_dir.path())?,
            Some(vec![canonical_root, second_root])
        );

        // 4) JSON 损坏时 recoverable_roots_from_meta 返回 Err（拒绝静默当单根覆盖）。
        std::fs::write(meta_path(index_dir.path()), b"{broken-json")?;
        assert!(recoverable_roots_from_meta(index_dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn meta_rmw_lock_serializes_concurrent_cursor_and_options_and_guards_generation() -> Result<()>
    {
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new().prefix("dowse-rmw-").tempdir()?;
        std::fs::write(target_dir.path().join("note.md"), "内容")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;
        let canonical_root = target_dir.path().canonicalize()?;
        let initial_gen = active_generation_id(index_dir.path());
        assert!(initial_gen.is_some());

        // 1) 代际校验：旧代际监听不得覆盖新代际的 USN 游标。
        let stale_ok = save_usn_cursor_if_generation(
            index_dir.path(),
            &"C:".to_string(),
            UsnCursor {
                journal_id: 1,
                next_usn: 100,
            },
            Some("gen-stale-old"),
        );
        assert!(!stale_ok);
        assert!(load_usn_cursors(index_dir.path()).is_empty());

        let match_ok = save_usn_cursor_if_generation(
            index_dir.path(),
            &"C:".to_string(),
            UsnCursor {
                journal_id: 2,
                next_usn: 200,
            },
            initial_gen.as_deref(),
        );
        assert!(match_ok);
        assert_eq!(
            load_usn_cursors(index_dir.path())
                .get("C:")
                .map(|c| c.next_usn),
            Some(200)
        );

        // 2) 多线程并发 RMW：一边高频更新 USN 游标，一边高频修改 RootOptions，双方修改均不得互相覆盖丢失。
        let idx_a = index_dir.path().to_path_buf();
        let idx_b = index_dir.path().to_path_buf();
        let root_for_opts = canonical_root.clone();
        let gen_for_cursor = initial_gen.clone();

        let t_cursor = std::thread::spawn(move || {
            for i in 1..=30i64 {
                assert!(save_usn_cursor_if_generation(
                    &idx_a,
                    &"D:".to_string(),
                    UsnCursor {
                        journal_id: 99,
                        next_usn: 1000 + i,
                    },
                    gen_for_cursor.as_deref(),
                ));
            }
        });
        let t_opts = std::thread::spawn(move || {
            for i in 1..=30 {
                set_root_options(
                    &idx_b,
                    &root_for_opts,
                    RootOptions {
                        respect_gitignore: Some(i % 2 == 0),
                        ocr_enabled: Some(false),
                        ..Default::default()
                    },
                )
                .unwrap();
            }
        });
        t_cursor.join().unwrap();
        t_opts.join().unwrap();

        assert_eq!(
            load_usn_cursors(index_dir.path())
                .get("D:")
                .map(|c| c.next_usn),
            Some(1030)
        );
        assert_eq!(
            root_options_for(index_dir.path(), &canonical_root)?,
            RootOptions {
                respect_gitignore: Some(true),
                ocr_enabled: Some(false),
                ..Default::default()
            }
        );
        Ok(())
    }

    #[test]
    fn cleanup_stale_generations_whitelists_flat_tantivy_files_and_cleans_without_meta()
    -> Result<()> {
        // 1) meta.json 尚不存在（首次建索引崩溃残留）：仍应清理 generations/gen-*。
        let fresh_dir = tempfile::tempdir()?;
        let orphan_gen = generation_dir(fresh_dir.path(), "gen-first-crash-0");
        std::fs::create_dir_all(&orphan_gen)?;
        std::fs::write(orphan_gen.join("seg.idx"), b"partial")?;
        assert_eq!(cleanup_stale_generations(fresh_dir.path()), 1);
        assert!(!orphan_gen.exists());

        // 2) 已激活代际索引下：只删白名单内的旧平铺 Tantivy 普通文件，绝不删未知子目录或用户普通文件！
        let index_dir = tempfile::tempdir()?;
        let target_dir = tempfile::Builder::new()
            .prefix("dowse-clean-wl-")
            .tempdir()?;
        std::fs::write(target_dir.path().join("a.md"), "hello")?;
        crate::rebuild_index(index_dir.path(), target_dir.path())?;

        let user_subdir = index_dir.path().join("user_notes_subdir");
        std::fs::create_dir_all(&user_subdir)?;
        std::fs::write(user_subdir.join("precious.md"), "never delete me")?;
        let user_file = index_dir.path().join("readme.txt");
        std::fs::write(&user_file, "keep user file")?;

        let flat_meta = index_dir.path().join("meta.json");
        let flat_seg = index_dir
            .path()
            .join("bc282482409f4af3b2074b4fd8ce5829.idx");
        let flat_del = index_dir
            .path()
            .join("bc282482409f4af3b2074b4fd8ce5829.10.del");
        std::fs::write(&flat_meta, b"{}")?;
        std::fs::write(&flat_seg, b"seg")?;
        std::fs::write(&flat_del, b"del")?;

        let removed = cleanup_stale_generations(index_dir.path());
        assert_eq!(removed, 3);
        assert!(!flat_meta.exists());
        assert!(!flat_seg.exists());
        assert!(!flat_del.exists());
        assert!(
            user_subdir.join("precious.md").is_file(),
            "未知子目录绝不能被误删"
        );
        assert!(user_file.is_file(), "非 Tantivy 普通文件绝不能被误删");

        // 3) 旧 schema_version 升级重建途中硬崩溃：meta.json 仍是旧版本号，必须能清理残留的未激活 gen-* 暂存目录，
        //    同时保护当前旧代际与平铺文件不被误删（P2-01）。
        let upgrade_sandbox = tempfile::tempdir()?;
        let upgrade_idx = upgrade_sandbox.path().join("index");
        std::fs::create_dir_all(&upgrade_idx)?;
        let legacy_flat_meta = upgrade_idx.join("meta.json");
        std::fs::write(&legacy_flat_meta, b"{}")?;
        let keep_old_gen = generation_dir(&upgrade_idx, "gen-legacy-active-1");
        let crashed_upgrade_gen = generation_dir(&upgrade_idx, "gen-upgrade-crashed-2");
        std::fs::create_dir_all(&keep_old_gen)?;
        std::fs::create_dir_all(&crashed_upgrade_gen)?;
        std::fs::write(crashed_upgrade_gen.join("partial.idx"), b"orphan")?;
        let old_schema_meta = serde_json::json!({
            "schema_version": 1,
            "roots": [target_dir.path()],
            "active_generation": "gen-legacy-active-1"
        });
        std::fs::write(
            meta_path(&upgrade_idx),
            serde_json::to_vec(&old_schema_meta)?,
        )?;
        assert_eq!(cleanup_stale_generations(&upgrade_idx), 1);
        assert!(
            !crashed_upgrade_gen.exists(),
            "升级崩溃残留的暂存代际必须被清理"
        );
        assert!(keep_old_gen.is_dir(), "旧版当前激活代际不得被误删");
        assert!(
            legacy_flat_meta.is_file(),
            "schema 尚未完成升级切换前不得提前清理平铺 Tantivy 文件"
        );
        Ok(())
    }

    #[test]
    fn path_is_same_or_inside_and_in_place_root_case_refresh() -> Result<()> {
        if cfg!(windows) {
            assert!(path_is_same_or_inside(
                Path::new(r"\\?\D:\Work\myapp\src\a.rs"),
                Path::new(r"D:\work\MyApp")
            ));
            assert!(!path_is_same_or_inside(
                Path::new(r"D:\foobar\a.rs"),
                Path::new(r"D:\foo")
            ));
            assert!(path_is_same_or_inside(
                Path::new(r"\\?\UNC\Server\Share\Proj\a.md"),
                Path::new(r"\\server\share\proj")
            ));
        }

        // 目录大小写变更（MyApp -> myapp）重注册时应原地刷新 meta.roots。
        let sandbox = tempfile::tempdir()?;
        let index_dir = sandbox.path().join("index");
        let upper_root = sandbox.path().join("MyApp");
        std::fs::create_dir_all(&upper_root)?;
        std::fs::write(upper_root.join("a.md"), "hello")?;
        crate::rebuild_index(&index_dir, &upper_root)?;

        if cfg!(windows) {
            let tmp_root = sandbox.path().join("myapp_tmp_rename");
            let lower_root = sandbox.path().join("myapp");
            std::fs::rename(&upper_root, &tmp_root)?;
            std::fs::rename(&tmp_root, &lower_root)?;
            let lower_canon = lower_root.canonicalize()?;

            register_root_with_cursors_and_options(&index_dir, &lower_canon, HashMap::new(), None)?;
            let roots = registered_roots(&index_dir)?;
            assert_eq!(roots, vec![lower_canon]);
        }
        Ok(())
    }
}
