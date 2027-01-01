//! 索引规则配置（[`IndexRules`]）：把原本硬编码在 `extract.rs`/`indexer.rs`
//! 里的三件事抽出来做成可配置项——排除目录名列表、追加的文本扩展名列表、
//! 单文件体积上限（MB）。规则持久化在索引目录旁的 `<index_dir>-rules.json`
//! （跟 meta.json 并列的兄弟文件，不是塞进索引目录里——全量重建会
//! `remove_dir_all` 整个索引目录，放里面会被连带删掉，用户配置得能扛过重建）。
//!
//! **无规则文件 / 字段缺失 / 解析失败一律回落默认值**，且默认值逐字节等于
//! 抽出前的硬编码行为（见各 `DEFAULT_*` 常量）——没配过规则的老索引、老用户
//! 感知不到任何差别。
//!
//! 生效方式选的是**进程级全局**（[`active_rules`]）而不是逐层穿参：`extract_text`/
//! `rebuild_index` 等是 `pub` 且被 dowse-app 依赖的稳定入口，改签名会破坏向后
//! 兼容；`walk_index_files`/`is_extractable` 又深埋在 USN 实时翻译、对账等多条
//! 调用链底部，逐个穿参改动面极大。改成"库的写入类入口（`rebuild_index_with_progress`/
//! `IndexUpdater::open`）在开工前把当前索引目录的规则加载进全局，底层函数读全局"
//! 这一种，改动最小，且让 dowse-app 无需改一行代码就自动尊重 rules.json。
//! 底层真正做判断的逻辑都拆成接收 `&IndexRules` 的纯函数（`*_with`），全局只是
//! 给零参公开入口兜底的环境态，纯函数本身可脱离全局单测。

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// 默认排除目录：依赖/构建产物或仓库内部数据，整棵跳过。等于抽出前
/// `indexer.rs` 里硬编码的 `SKIP_DIRS`。
const DEFAULT_EXCLUDE_DIRS: &[&str] = &["node_modules", "target", ".git", ".venv", "__pycache__"];

/// 默认单文件体积上限（MB）：超过就跳过，防止索引一个巨型日志把内存吃穿。
/// 等于抽出前 `extract.rs` 里硬编码的 `MAX_FILE_BYTES`（20MB）。
const DEFAULT_MAX_FILE_MB: u64 = 20;

/// 单文件体积上限的最小/最大允许范围（MB）：防止用户手改 `rules.json` 填入 `0`
/// （导致所有文件被跳过）或超大值（如 `999999` 导致 `fs::read` 整文件读入触发 OOM）。
pub const MIN_MAX_FILE_MB: u64 = 1;
pub const MAX_MAX_FILE_MB: u64 = 256;

/// 超过纯文本上限的文本/代码/数据文件（如十几 MB 的 CSV/JSON/Log）默认只截取开头
/// 多少 KB 纳入索引（保证文件名与表头/字段名可搜，同时避免正文索引膨胀）。`0` 表示关闭。
const DEFAULT_HEAD_ONLY_TEXT_KB: u64 = 32;
/// 超限纯文本头部截取的硬上限（4 MB），防止异常配置把头部截取退化成整文件 OOM 读取。
const MAX_HEAD_ONLY_TEXT_KB: u64 = 4096;

/// 再多只会互相等磁盘和内存。
pub(crate) const MAX_READ_THREADS: u64 = 64;

const DEFAULT_SAVE_EVERY_MIN: u64 = 5;
/// 一天。再长就等于关掉了。
const MAX_SAVE_EVERY_MIN: u64 = 24 * 60;

/// 可配置的索引规则。三个字段分别对应抽出前散落在两个模块里的三处硬编码，
/// 默认值逐字节等于原行为（见 [`IndexRules::default`]）。
///
/// 字段各自带 `#[serde(default)]`：老 rules.json 缺某个字段、或者手写时漏了
/// 一项，反序列化时该字段静默补默认值，而不是整份解析失败——容错优先。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexRules {
    /// 整棵跳过的目录名列表（精确名匹配）。另外，任何以 `.` 开头的目录始终
    /// 被跳过（内建结构规则，不受这个列表增删影响，见 `IndexRules::is_dir_excluded`）。
    #[serde(default = "default_exclude_dirs")]
    pub exclude_dirs: Vec<String>,
    /// 明确排除的文件扩展名列表（不含点、小写），优先级高于内建白名单、Office/PDF/
    /// Jupyter、图片 OCR 与 `extra_text_exts`——例如排除 `csv`, `tsv`, `log`。
    #[serde(default)]
    pub exclude_exts: Vec<String>,
    /// 全局路径/文件名忽略模式（兼容 `.gitignore` 语法，如 `*.min.js`、`Cargo.lock`、`dist/`）。
    /// 先于各目录的 `.gitignore` 与 `.dowseignore` 作为基础层生效，可被局部 `.dowseignore` 的 `!` 取反放行。
    #[serde(default)]
    pub ignore_patterns: Vec<String>,
    /// 在内建文本扩展名白名单之外**追加**认定为纯文本的扩展名（不含点、小写）。
    /// 只追加、不覆盖内建白名单，命中的文件按纯文本读（自动探测编码）。
    #[serde(default)]
    pub extra_text_exts: Vec<String>,
    /// 单文件体积上限（MB）。超过上限的文件不抽取、跳过。
    #[serde(default = "default_max_file_mb")]
    pub max_file_mb: u64,
    /// 纯文本/代码/数据类文件的独立体积上限（MB，含内建 `TEXT_EXTS`、无扩展名文本与
    /// `extra_text_exts`）。设为 `None`（或 `0`）表示跟随 `max_file_mb`；设置较小值
    /// （如 `2` MB）可挡住代码仓里巨大的临时 CSV/JSON/HTML/日志，同时不影响大 PDF。
    #[serde(default)]
    pub max_text_file_mb: Option<u64>,
    /// 超出 `max_text_file_mb`（或 `max_file_mb`）的纯文本/代码/数据文件（如巨型 CSV/JSON/日志），
    /// 改为只读取开头多少 KB 写入索引（保留文件名与表头/前几十行样本）；设为 `0` 则直接跳过。
    #[serde(default = "default_head_only_text_kb")]
    pub head_only_text_kb: u64,
    /// 是否跳过尚未下载到本地的云盘占位文件/目录（OneDrive、iCloud、群晖 NAS Drive 等
    /// 带 `OFFLINE` / `RECALL_ON_OPEN` / `RECALL_ON_DATA_ACCESS` 属性的占位项）。
    /// 默认开启，避免建索引或后台监听时触发云盘自动批量下载（Issue #81）。
    #[serde(default = "default_skip_cloud_placeholders")]
    pub skip_cloud_placeholders: bool,
    /// 是否尊重目录树中的 `.gitignore`（含所在 Git 仓根的 `.gitignore`）规则。
    /// `.dowseignore` 始终生效（无论此开关开启与否），且在同目录内优先级高于 `.gitignore`。
    #[serde(default = "default_respect_gitignore")]
    pub respect_gitignore: bool,
    /// 对账写索引时每隔多少分钟保存一次，中途断电或崩溃最多丢这么久的工作。
    /// `0` 表示只在最后保存。
    #[serde(default = "default_save_every_min")]
    pub save_every_min: u64,
    /// 同时读几个文件、列几个目录。`0` 表示自动：CPU 线程数的四分之一，最多 8 个，
    /// 机械硬盘最多 2 个。
    #[serde(default)]
    pub read_threads: u64,
}

fn default_exclude_dirs() -> Vec<String> {
    DEFAULT_EXCLUDE_DIRS.iter().map(|s| s.to_string()).collect()
}

fn default_max_file_mb() -> u64 {
    DEFAULT_MAX_FILE_MB
}

fn default_head_only_text_kb() -> u64 {
    DEFAULT_HEAD_ONLY_TEXT_KB
}

fn default_skip_cloud_placeholders() -> bool {
    true
}

fn default_respect_gitignore() -> bool {
    true
}

fn default_save_every_min() -> u64 {
    DEFAULT_SAVE_EVERY_MIN
}

impl Default for IndexRules {
    /// 默认规则：排除 node_modules/target/.git/.venv/__pycache__、不排除/追加扩展名、
    /// 单文件上限 20MB（纯文本跟随该上限，超限纯文本只索前 32 KB）、跳过未下载的云端占位文件、
    /// 尊重 .gitignore/.dowseignore。
    fn default() -> Self {
        Self {
            exclude_dirs: default_exclude_dirs(),
            exclude_exts: Vec::new(),
            ignore_patterns: Vec::new(),
            extra_text_exts: Vec::new(),
            max_file_mb: DEFAULT_MAX_FILE_MB,
            max_text_file_mb: None,
            head_only_text_kb: DEFAULT_HEAD_ONLY_TEXT_KB,
            skip_cloud_placeholders: default_skip_cloud_placeholders(),
            respect_gitignore: default_respect_gitignore(),
            save_every_min: DEFAULT_SAVE_EVERY_MIN,
            read_threads: 0,
        }
    }
}

impl IndexRules {
    /// 把用户/文件里可能不规整的写法拉直：目录名去空白、去空项、去重（保序）；
    /// 排除/追加扩展名去空白、剥掉可能带的前导点、统一小写、去空项、去重（保序）；
    /// `max_text_file_mb` 为 `Some(0)` 时归一为 `None`（代表跟随 `max_file_mb`）。
    /// 加载和保存两头都过一遍，索引期比对时不用再关心大小写/带不带点这些差异。
    pub fn normalize(&mut self) {
        self.exclude_dirs = dedup_preserving_order(
            self.exclude_dirs
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        );
        self.exclude_exts = dedup_preserving_order(
            self.exclude_exts
                .iter()
                .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|s| !s.is_empty()),
        );
        self.ignore_patterns = dedup_preserving_order(
            self.ignore_patterns
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        );
        self.extra_text_exts = dedup_preserving_order(
            self.extra_text_exts
                .iter()
                .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|s| !s.is_empty()),
        );
        self.max_file_mb = self.max_file_mb.clamp(MIN_MAX_FILE_MB, MAX_MAX_FILE_MB);
        self.max_text_file_mb = match self.max_text_file_mb {
            None | Some(0) => None,
            Some(mb) => Some(mb.clamp(MIN_MAX_FILE_MB, MAX_MAX_FILE_MB)),
        };
        if self.head_only_text_kb > MAX_HEAD_ONLY_TEXT_KB {
            self.head_only_text_kb = MAX_HEAD_ONLY_TEXT_KB;
        }
        self.save_every_min = self.save_every_min.min(MAX_SAVE_EVERY_MIN);
        self.read_threads = self.read_threads.min(MAX_READ_THREADS);
    }

    /// 两次保存之间最多隔多久；`None` 表示只在最后保存。
    pub(crate) fn save_interval(&self) -> Option<Duration> {
        let minutes = self.save_every_min.min(MAX_SAVE_EVERY_MIN);
        (minutes > 0).then(|| Duration::from_secs(minutes * 60))
    }

    /// 单文件体积上限换算成字节。即使用户直接构造 `IndexRules` 未调用 `normalize()`，
    /// 这里也强制夹紧在 `MIN_MAX_FILE_MB..=MAX_MAX_FILE_MB`（1..=256 MB），防止 `fs::read` OOM。
    pub(crate) fn max_file_bytes(&self) -> u64 {
        self.max_file_mb
            .clamp(MIN_MAX_FILE_MB, MAX_MAX_FILE_MB)
            .saturating_mul(1024 * 1024)
    }

    /// 纯文本/代码/数据文件的有效体积上限（字节）：若配了 `max_text_file_mb`，
    /// 取它与夹紧后 `max_file_mb` 的较小值（防止配得比总上限还大）；未配置则跟随 `max_file_mb`。
    pub(crate) fn effective_max_text_file_bytes(&self) -> u64 {
        let cap_mb = self.max_file_mb.clamp(MIN_MAX_FILE_MB, MAX_MAX_FILE_MB);
        let mb = self
            .max_text_file_mb
            .filter(|&v| v > 0)
            .unwrap_or(cap_mb)
            .min(cap_mb);
        mb.saturating_mul(1024 * 1024)
    }

    /// 超限纯文本文件只索引头部的字节预算（`0` 表示关闭头部截取、超限直接跳过）。
    pub(crate) fn head_only_text_bytes(&self) -> u64 {
        self.head_only_text_kb
            .min(MAX_HEAD_ONLY_TEXT_KB)
            .saturating_mul(1024)
    }

    /// 这个目录名是否该整棵跳过：命中排除列表，或者以 `.` 开头（隐藏目录），
    /// 或者属于 Windows / NAS 的系统回收站与卷元数据目录。后两者是内建结构规则，
    /// 等于抽出前 `walk_index_files` 里 `name.starts_with('.')` 那一条的扩展，
    /// 跟可配置的排除列表叠加生效。Windows 下排除目录匹配大小写不敏感。
    pub(crate) fn is_dir_excluded(&self, name: &str) -> bool {
        name.starts_with('.')
            || is_builtin_system_or_trash_dir(name)
            || self.exclude_dirs.iter().any(|d| dir_name_matches(d, name))
    }

    /// 这个扩展名是否在排除列表里（调用方保证传进来的是小写、不含点）。
    pub(crate) fn is_ext_excluded(&self, ext: &str) -> bool {
        self.exclude_exts.iter().any(|e| e == ext)
    }

    /// 给定路径的扩展名是否在排除列表里（大小写不敏感；无扩展名返回 `false`）。
    pub(crate) fn is_path_ext_excluded(&self, path: &Path) -> bool {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        let ext = ext.to_ascii_lowercase();
        self.is_ext_excluded(&ext)
    }

    /// 这个扩展名是否在追加白名单里（调用方保证传进来的是小写、不含点）。
    pub(crate) fn is_extra_text_ext(&self, ext: &str) -> bool {
        self.extra_text_exts.iter().any(|e| e == ext)
    }

    /// `path` 从 `root` 往下数，中间是否穿过了任一被排除的目录。给 MFT 快速
    /// 枚举那条路径用：它不像 walkdir 那样能在下钻时按目录剪枝，只能拿到重建好
    /// 的完整文件路径再逐条判定，这样才能让"快车道"跟 `walk_index_files` 的排除
    /// 口径一致（否则 node_modules 之类在快车道会照进索引）。只看中间目录段，
    /// 不看文件名本身。
    pub(crate) fn path_under_excluded_dir(&self, path: &Path, root: &Path) -> bool {
        self.path_has_excluded_dir(path, root, false)
    }

    /// 目录事件自身或它的任一祖先目录是否应被排除。和
    /// [`Self::path_under_excluded_dir`] 的区别只在于：这里最后一段也是目录，
    /// 因而参与判断。
    pub(crate) fn dir_under_excluded_dir(&self, path: &Path, root: &Path) -> bool {
        self.path_has_excluded_dir(path, root, true)
    }

    fn path_has_excluded_dir(&self, path: &Path, root: &Path, include_last: bool) -> bool {
        let Some(rel_comps) = crate::meta::relative_components_inside(path, root) else {
            return false;
        };
        let dir_count = if include_last {
            rel_comps.len()
        } else {
            rel_comps.len().saturating_sub(1)
        };
        for name in rel_comps.iter().take(dir_count) {
            if self.is_dir_excluded(name) {
                return true;
            }
        }
        false
    }
}

/// Windows / NAS 系统回收站与卷元数据目录：即便用户直接选整盘根目录（如 `D:\`、`E:\`）
/// 建索引，也不应把已删除文件或卷恢复元数据索引出来。不放入 `DEFAULT_EXCLUDE_DIRS`，
/// 避免破坏默认配置的既有序列化断言。
fn is_builtin_system_or_trash_dir(name: &str) -> bool {
    const BUILTIN_SYSTEM_DIRS: &[&str] = &[
        "$recycle.bin",
        "$nsec.recycle.bin",
        "system volume information",
        "#recycle",
        "@eadir",
        "$sysreset",
        "$winreagent",
        "$windows.~bt",
        "$windows.~ws",
        "found.000",
    ];
    BUILTIN_SYSTEM_DIRS
        .iter()
        .any(|d| d.eq_ignore_ascii_case(name))
}

fn dir_name_matches(rule_entry: &str, candidate: &str) -> bool {
    #[cfg(windows)]
    {
        if rule_entry.is_ascii() && candidate.is_ascii() {
            rule_entry.eq_ignore_ascii_case(candidate)
        } else {
            rule_entry.to_lowercase() == candidate.to_lowercase()
        }
    }
    #[cfg(not(windows))]
    {
        rule_entry == candidate
    }
}

/// 保序去重：Vec 通常只有个位数项，线性 `contains` 足够，不值得引额外依赖。
fn dedup_preserving_order(items: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// 规则文件放在索引目录的**兄弟**位置（`<index_dir>-rules.json`），跟 meta.json
/// 同一套摆法、同一个理由：全量重建 `remove_dir_all` 整个索引目录，放里面会被
/// 一起删掉，而规则是要扛过重建的用户配置。
fn rules_path(index_dir: &Path) -> PathBuf {
    let stem = index_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dowse-index");
    index_dir.with_file_name(format!("{stem}-rules.json"))
}

/// 从索引目录读规则，容错优先：
/// - 文件不存在（从没配过规则，最常见）→ 静默返回默认规则；
/// - 解析失败（文件被改坏）→ 打一行告警后返回默认规则，不让一份坏配置把
///   建索引/监听整条流水线卡死；
/// - 字段缺失 → 由 `#[serde(default)]` 逐字段补默认值。
///
/// 读到的规则统一 `normalize` 一遍再返回。
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use dowse::load_rules;
///
/// // 没有 rules.json 时返回默认规则，永不报错。
/// let rules = load_rules(Path::new("./my-index"));
/// assert_eq!(rules.max_file_mb, 20);
/// ```
pub fn load_rules(index_dir: &Path) -> IndexRules {
    let path = rules_path(index_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        // 没有规则文件就是"用默认规则"，不是错误，不打日志。
        Err(_) => return IndexRules::default(),
    };
    match serde_json::from_slice::<IndexRules>(&bytes) {
        Ok(mut rules) => {
            rules.normalize();
            rules
        }
        Err(err) => {
            crate::diag::log_warn(
                "rules",
                tr!(
                    "规则文件 {} 解析失败，本次回落到默认规则: {err}",
                    crate::display_path(&path.to_string_lossy())
                ),
            );
            IndexRules::default()
        }
    }
}

/// 把规则写进索引目录旁的 rules.json（写前先 `normalize`）。CLI 的
/// `dowse rules set` 用它落盘。
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// use std::path::Path;
/// use dowse::{IndexRules, save_rules};
///
/// let mut rules = IndexRules::default();
/// rules.max_file_mb = 50;
/// save_rules(Path::new("./my-index"), &rules)?;
/// # Ok(())
/// # }
/// ```
pub fn save_rules(index_dir: &Path, rules: &IndexRules) -> Result<()> {
    let mut rules = rules.clone();
    rules.normalize();
    let path = rules_path(index_dir);
    let bytes = serde_json::to_vec_pretty(&rules)?;
    crate::meta::atomic_write_file(&path, &bytes).context(crate::i18n::tr_str("写规则文件失败"))?;
    Ok(())
}

/// 进程级当前生效规则。用 `Arc` 包住，[`active_rules`] 取的时候只 bump 一次
/// 引用计数、不深拷贝——建索引热循环里每个文件都会取一次，深拷贝几个 Vec<String>
/// 在几十万文件规模上是白白的开销。
///
/// 边界假定：**单进程同时只服务一个活动索引目录**。CLI 和 dowse-app 都满足
/// （固定用 `%LOCALAPPDATA%\dowse` 下的单一索引，多根共用一份）。库消费者若在
/// 同一进程内对两个不同索引目录并发 `IndexUpdater::open`/`rebuild_index`，后
/// 开工的会覆盖这份全局，先开工的后续读到的是别人的规则——需要那种用法时应
/// 把规则穿参下沉（各 `*_with(&IndexRules)` 纯函数已备好），而不是继续用全局。
fn active_lock() -> &'static RwLock<Arc<IndexRules>> {
    static ACTIVE: OnceLock<RwLock<Arc<IndexRules>>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(Arc::new(IndexRules::default())))
}

/// 取当前进程生效的规则（廉价克隆：只 bump `Arc` 引用计数）。底层的
/// `extract_text`/`is_extractable`/`walk_index_files` 等零参公开入口读它兜底。
/// 锁中毒时取内层值继续用，跟本 crate 其它锁一致，不因一次 panic 连锁瘫痪。
pub(crate) fn active_rules() -> Arc<IndexRules> {
    active_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 设置当前进程生效的规则。
pub(crate) fn set_active_rules(rules: IndexRules) {
    *active_lock().write().unwrap_or_else(|e| e.into_inner()) = Arc::new(rules);
}

/// 从索引目录加载规则并设为当前进程生效规则，返回加载到的规则。库的写入类
/// 入口（`rebuild_index_with_progress`/`IndexUpdater::open`）在开工前调一次，
/// 让本次建索引/监听尊重这个索引目录旁的 rules.json。
pub(crate) fn load_active_rules(index_dir: &Path) -> IndexRules {
    let rules = load_rules(index_dir);
    set_active_rules(rules.clone());
    rules
}

/// 重新从索引目录加载 `rules.json` 并立即更新当前进程生效规则。
///
/// 给桌面端设置面板在 `save_rules` 之后调用，让常驻监听与后台 OCR 无需重启进程就能
/// 立刻尊重新的过滤开关（例如刚开启的 `skip_cloud_placeholders`）；不直接放进
/// `save_rules` 是为了避免并行单测在不同 tempdir 上写规则时污染进程级全局状态。
pub fn reload_active_rules(index_dir: &Path) -> IndexRules {
    load_active_rules(index_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_pre_config_hardcoded_behavior() {
        let rules = IndexRules::default();
        assert_eq!(
            rules.exclude_dirs,
            vec!["node_modules", "target", ".git", ".venv", "__pycache__"]
        );
        assert!(rules.exclude_exts.is_empty());
        assert!(rules.ignore_patterns.is_empty());
        assert!(rules.extra_text_exts.is_empty());
        assert_eq!(rules.max_file_mb, 20);
        assert_eq!(rules.max_text_file_mb, None);
        assert_eq!(rules.head_only_text_kb, 32);
        assert!(rules.skip_cloud_placeholders);
        assert!(rules.respect_gitignore);
        // 逐字节等于抽出前 extract.rs 的 MAX_FILE_BYTES。
        assert_eq!(rules.max_file_bytes(), 20 * 1024 * 1024);
        assert_eq!(rules.effective_max_text_file_bytes(), 20 * 1024 * 1024);
        assert_eq!(rules.head_only_text_bytes(), 32 * 1024);
    }

    #[test]
    fn missing_rules_file_falls_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        // 从没写过 rules.json：返回默认，不报错。
        assert_eq!(load_rules(dir.path()), IndexRules::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("index");
        let rules = IndexRules {
            exclude_dirs: vec!["node_modules".into(), "dist".into()],
            exclude_exts: vec!["csv".into(), "log".into()],
            ignore_patterns: vec!["*.min.js".into(), "Cargo.lock".into()],
            extra_text_exts: vec!["rst".into(), "adoc".into()],
            max_file_mb: 64,
            max_text_file_mb: Some(2),
            head_only_text_kb: 16,
            skip_cloud_placeholders: false,
            respect_gitignore: false,
            save_every_min: 30,
            read_threads: 3,
        };
        save_rules(&index_dir, &rules).unwrap();
        assert_eq!(load_rules(&index_dir), rules);
    }

    #[test]
    fn missing_field_in_json_falls_back_per_field() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("idx");
        std::fs::create_dir_all(&index_dir).unwrap();
        // 只写了 max_file_mb，另几个字段缺失——应各自补默认值，而不是整份失败。
        let path = rules_path(&index_dir);
        std::fs::write(&path, r#"{"max_file_mb": 7}"#).unwrap();

        let rules = load_rules(&index_dir);
        assert_eq!(rules.max_file_mb, 7);
        assert_eq!(rules.exclude_dirs, default_exclude_dirs());
        assert!(rules.exclude_exts.is_empty());
        assert!(rules.ignore_patterns.is_empty());
        assert!(rules.extra_text_exts.is_empty());
        assert_eq!(rules.max_text_file_mb, None);
        assert_eq!(rules.head_only_text_kb, 32);
        assert_eq!(rules.save_every_min, 5);
        assert!(
            rules.skip_cloud_placeholders,
            "旧版 rules.json 缺省 skip_cloud_placeholders 时应默认开启保护"
        );
        assert!(
            rules.respect_gitignore,
            "旧版 rules.json 缺省 respect_gitignore 时应默认尊重 .gitignore"
        );
    }

    #[test]
    fn corrupted_json_falls_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("idx");
        std::fs::create_dir_all(&index_dir).unwrap();
        std::fs::write(rules_path(&index_dir), b"this is not json at all {[").unwrap();

        assert_eq!(load_rules(&index_dir), IndexRules::default());
    }

    #[test]
    fn normalize_lowercases_strips_dots_and_dedups() {
        let mut rules = IndexRules {
            exclude_dirs: vec![
                " node_modules ".into(),
                "dist".into(),
                "dist".into(),
                "".into(),
            ],
            exclude_exts: vec![" .CSV ".into(), "log".into(), "LOG".into(), "".into()],
            ignore_patterns: vec![
                " *.min.js ".into(),
                "Cargo.lock".into(),
                "Cargo.lock".into(),
                "".into(),
            ],
            extra_text_exts: vec![".RST".into(), "adoc".into(), "ADOC".into(), " ".into()],
            max_file_mb: 10,
            max_text_file_mb: Some(0),
            head_only_text_kb: 32,
            skip_cloud_placeholders: true,
            respect_gitignore: true,
            save_every_min: 99_999,
            read_threads: 1000,
        };
        rules.normalize();
        assert_eq!(rules.save_every_min, MAX_SAVE_EVERY_MIN);
        assert_eq!(rules.read_threads, MAX_READ_THREADS);
        assert_eq!(rules.exclude_dirs, vec!["node_modules", "dist"]);
        assert_eq!(rules.exclude_exts, vec!["csv", "log"]);
        assert_eq!(rules.ignore_patterns, vec!["*.min.js", "Cargo.lock"]);
        assert_eq!(rules.extra_text_exts, vec!["rst", "adoc"]);
        assert_eq!(rules.max_text_file_mb, None);
    }

    #[test]
    fn effective_max_text_file_bytes_respects_cap_and_clamping() {
        let inherited = IndexRules {
            max_file_mb: 20,
            max_text_file_mb: None,
            ..IndexRules::default()
        };
        assert_eq!(inherited.effective_max_text_file_bytes(), 20 * 1024 * 1024);

        let tighter = IndexRules {
            max_file_mb: 20,
            max_text_file_mb: Some(2),
            ..IndexRules::default()
        };
        assert_eq!(tighter.effective_max_text_file_bytes(), 2 * 1024 * 1024);

        let clamped = IndexRules {
            max_file_mb: 5,
            max_text_file_mb: Some(50),
            ..IndexRules::default()
        };
        assert_eq!(clamped.effective_max_text_file_bytes(), 5 * 1024 * 1024);
    }

    #[test]
    fn is_path_ext_excluded_matches_case_insensitively() {
        let rules = IndexRules {
            exclude_exts: vec!["csv".into(), "log".into()],
            ..IndexRules::default()
        };
        assert!(rules.is_path_ext_excluded(Path::new("/proj/DATA.CSV")));
        assert!(rules.is_path_ext_excluded(Path::new("/proj/run.log")));
        assert!(!rules.is_path_ext_excluded(Path::new("/proj/README.md")));
        assert!(!rules.is_path_ext_excluded(Path::new("/proj/Makefile")));
    }

    #[test]
    fn is_dir_excluded_covers_list_and_dot_prefix() {
        let rules = IndexRules {
            exclude_dirs: vec!["build".into()],
            ..IndexRules::default()
        };
        assert!(rules.is_dir_excluded("build"));
        assert!(rules.is_dir_excluded(".git"), "点开头的隐藏目录始终排除");
        assert!(!rules.is_dir_excluded("src"));
        // 不在自定义列表里的默认目录名不再被排除——列表是整体替换语义。
        assert!(!rules.is_dir_excluded("node_modules"));
    }

    #[test]
    fn is_dir_excluded_blocks_system_trash_and_matches_case_insensitively_on_windows() {
        let rules = IndexRules {
            exclude_dirs: vec!["Node_Modules".into(), "Target".into()],
            ..IndexRules::default()
        };
        for sys_dir in [
            "$RECYCLE.BIN",
            "$Recycle.Bin",
            "$NSEC.RECYCLE.BIN",
            "System Volume Information",
            "#recycle",
            "@eaDir",
            "$SysReset",
            "$WinREAgent",
            "$Windows.~BT",
            "$Windows.~WS",
            "found.000",
        ] {
            assert!(
                rules.is_dir_excluded(sys_dir),
                "系统/回收站目录应被内建规则排除: {sys_dir}"
            );
        }
        if cfg!(windows) {
            assert!(rules.is_dir_excluded("node_modules"));
            assert!(rules.is_dir_excluded("TARGET"));
        }
    }

    #[test]
    fn path_under_excluded_dir_checks_intermediate_dirs_only() {
        let rules = IndexRules {
            exclude_dirs: vec!["node_modules".into()],
            ..IndexRules::default()
        };
        let root = Path::new("/proj");
        assert!(rules.path_under_excluded_dir(Path::new("/proj/node_modules/x/a.js"), root));
        assert!(!rules.path_under_excluded_dir(Path::new("/proj/src/a.rs"), root));
        // 文件名恰好叫 node_modules 不该被误伤——只看中间目录段。
        assert!(!rules.path_under_excluded_dir(Path::new("/proj/src/node_modules"), root));
    }

    #[test]
    fn max_file_mb_is_clamped_to_safe_bounds_on_load_and_byte_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let idx_zero = dir.path().join("idx_zero");
        let idx_huge = dir.path().join("idx_huge");

        std::fs::write(
            rules_path(&idx_zero),
            r#"{"max_file_mb": 0, "max_text_file_mb": 0}"#,
        )
        .unwrap();
        let zero_rules = load_rules(&idx_zero);
        assert_eq!(zero_rules.max_file_mb, MIN_MAX_FILE_MB);
        assert_eq!(zero_rules.max_text_file_mb, None);
        assert_eq!(zero_rules.max_file_bytes(), MIN_MAX_FILE_MB * 1024 * 1024);

        std::fs::write(
            rules_path(&idx_huge),
            r#"{"max_file_mb": 999999, "max_text_file_mb": 888888, "head_only_text_kb": 999999}"#,
        )
        .unwrap();
        let huge_rules = load_rules(&idx_huge);
        assert_eq!(huge_rules.max_file_mb, MAX_MAX_FILE_MB);
        assert_eq!(huge_rules.max_text_file_mb, Some(MAX_MAX_FILE_MB));
        assert_eq!(huge_rules.head_only_text_kb, MAX_HEAD_ONLY_TEXT_KB);
        assert_eq!(huge_rules.max_file_bytes(), MAX_MAX_FILE_MB * 1024 * 1024);
        assert_eq!(
            huge_rules.effective_max_text_file_bytes(),
            MAX_MAX_FILE_MB * 1024 * 1024
        );

        // 未调用 normalize() 直接由结构体计算字节上限时同样受硬上限保护。
        let unnormalized = IndexRules {
            max_file_mb: u64::MAX,
            max_text_file_mb: Some(u64::MAX),
            head_only_text_kb: u64::MAX,
            ..IndexRules::default()
        };
        assert_eq!(unnormalized.max_file_bytes(), MAX_MAX_FILE_MB * 1024 * 1024);
        assert_eq!(
            unnormalized.effective_max_text_file_bytes(),
            MAX_MAX_FILE_MB * 1024 * 1024
        );
        assert_eq!(
            unnormalized.head_only_text_bytes(),
            MAX_HEAD_ONLY_TEXT_KB * 1024
        );
    }
}
