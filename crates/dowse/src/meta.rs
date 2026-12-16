//! 索引目录旁的元数据文件（`<index_dir>-meta.json`）：schema 版本号、已注册
//! 的索引根目录列表（[`IndexMeta::roots`]）、每个卷的 USN 游标基线。打开索引
//! 前用 [`ensure_schema_version`] 校验版本，不匹配就报错提示重建，不做静默
//! 迁移。[`registered_roots`] 是对外读根列表的入口。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::cursor::{UsnCursor, VolumeKey};

/// 代际全量重建存放各代 tantivy 索引的子目录名（`<index_dir>/generations/<gen_id>`）。
pub(crate) const GENERATIONS_SUBDIR: &str = "generations";

static META_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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
/// "逐根增删"：全量重建（`finish_rebuild`）仍然整份覆盖，但 [`append_root`]/
/// [`remove_root`] 只增删列表里的一项，其余字段原样保留。字段本身的类型/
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

    /// 是否全部为默认继承态（未配置任何覆写项）。
    pub fn is_default(&self) -> bool {
        self.respect_gitignore.is_none() && self.ocr_enabled.is_none()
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
}

impl IndexMeta {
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
        format!(
            "读不到索引元数据 {}——索引可能是旧版本或已损坏，请重建索引",
            path.display()
        )
    })?;
    serde_json::from_slice(&bytes).context("索引元数据解析失败，请重建索引")
}

pub(crate) fn save_meta(index_dir: &Path, meta: &IndexMeta) -> Result<()> {
    let path = meta_path(index_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(meta)?;
    let seq = META_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".{}.tmp.{}.{seq}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("index-meta.json"),
        std::process::id()
    ));

    // 先写同目录临时文件并 fsync，再同卷原子 rename 替换目标 meta.json：
    // 崩溃发生在任意一行，磁盘上要么是旧版完整 meta，要么是新版完整 meta，绝不会出现
    // 半截 JSON 或 active_generation 与 roots 不一致的撕裂状态（Issue #52）。
    {
        let mut f = std::fs::File::create(&tmp)
            .with_context(|| format!("创建索引元数据临时文件失败: {}", tmp.display()))?;
        f.write_all(&bytes)
            .with_context(|| format!("写入索引元数据临时文件失败: {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("刷新索引元数据临时文件失败: {}", tmp.display()))?;
    }

    let mut delay = std::time::Duration::from_millis(25);
    let mut last_err = None;
    for _ in 0..5 {
        match std::fs::rename(&tmp, &path) {
            Ok(()) => return Ok(()),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AlreadyExists
                ) || err.raw_os_error() == Some(32) =>
            {
                last_err = Some(err);
                std::thread::sleep(delay);
                delay *= 2;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(err).context("原子替换索引元数据失败");
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(last_err.expect("重试循环至少记录一次错误")).context("原子替换索引元数据失败")
}

fn is_safe_generation_id(gen_id: &str) -> bool {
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
pub(crate) fn active_tantivy_dir(index_dir: &Path) -> Result<PathBuf> {
    let meta = ensure_schema_version(index_dir)?;
    match meta.active_generation.as_deref() {
        Some(gen_id) => {
            if !is_safe_generation_id(gen_id) {
                bail!("索引元数据中的代际标识无效: \"{gen_id}\"，请重建索引");
            }
            Ok(generation_dir(index_dir, gen_id))
        }
        None => Ok(index_dir.to_path_buf()),
    }
}

/// 清理已淘汰的旧索引代际和异常中断遗留的暂存目录（Issue #52）。
///
/// 安全不变量：
/// - 仅在成功读取有效 `index-meta.json` 时才执行清理；若元数据不可读或缺失，不做任何删除。
/// - 永远跳过当前 `active_generation` 对应的目录。
/// - 若某个旧代际目录仍被只读进程（如常驻 MCP / 旧 `Searcher`）占用而无法删除，
///   记录日志并跳过，留待下次启动或重建再扫，绝不干扰当前可用索引。
/// - 当索引已切换到代际布局（`active_generation.is_some()`）时，顺带清理旧版平铺
///   遗留在 `<index_dir>` 根目录下的非 `generations` 文件/目录。
///
/// 返回本次成功移除的旧代际/旧平铺项数量。
pub fn cleanup_stale_generations(index_dir: &Path) -> usize {
    let Ok(meta) = load_meta(index_dir) else {
        return 0;
    };
    if meta.schema_version != SCHEMA_VERSION {
        return 0;
    }
    let active_gen = meta.active_generation.as_deref();
    if let Some(gen_id) = active_gen
        && !is_safe_generation_id(gen_id)
    {
        return 0;
    }

    let mut removed = 0usize;
    let gens_root = index_dir.join(GENERATIONS_SUBDIR);
    if let Ok(entries) = std::fs::read_dir(&gens_root) {
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if active_gen.is_some_and(|active| active == name_str.as_ref()) {
                continue;
            }
            let path = entry.path();
            let res = if path.is_dir() {
                crate::indexer::remove_dir_all_retrying(&path)
            } else {
                std::fs::remove_file(&path)
            };
            match res {
                Ok(()) => removed += 1,
                Err(err) => {
                    crate::diag::log_warn(
                        "meta",
                        format!(
                            "清理旧索引代际 {} 暂未成功（可能仍有读取句柄），稍后重试: {err}",
                            crate::display_path(&path.to_string_lossy())
                        ),
                    );
                }
            }
        }
    }

    // 已切换至代际布局时，顺手清理旧版平铺遗留在 index_dir 根目录下的 tantivy 段文件。
    if active_gen.is_some()
        && let Ok(entries) = std::fs::read_dir(index_dir)
    {
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name();
            if name.to_string_lossy() == GENERATIONS_SUBDIR {
                continue;
            }
            let path = entry.path();
            let res = if path.is_dir() {
                crate::indexer::remove_dir_all_retrying(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if res.is_ok() {
                removed += 1;
            }
        }
    }

    removed
}

/// 读出已注册的 USN 游标（里程碑 6，按卷）。纯粹是"能不能走快速追平"的
/// 优化信号，读不到就当没有——不返回 Err、不影响调用方的主流程（对照
/// `usn_cursors` 字段本身"可选优化信息"的定位）。
pub(crate) fn load_usn_cursors(index_dir: &Path) -> HashMap<VolumeKey, UsnCursor> {
    load_meta(index_dir)
        .map(|meta| meta.usn_cursors)
        .unwrap_or_default()
}

/// 更新单个卷的 USN 游标，其余字段原样保留。读不到现有 meta（索引还没建过、
/// 或者刚好在被并发重建）就放弃，只打日志——游标持久化失败最多导致下次
/// 启动退回 mtime 全扫对账，不是数据安全问题，不值得把调用方搞挂。
pub(crate) fn save_usn_cursor(index_dir: &Path, volume: &VolumeKey, cursor: UsnCursor) {
    let mut meta = match load_meta(index_dir) {
        Ok(meta) => meta,
        Err(err) => {
            crate::diag::log_warn(
                "meta",
                format!("持久化 USN 游标失败（读不到索引元数据，{volume}）: {err:#}"),
            );
            return;
        }
    };
    meta.usn_cursors.insert(volume.clone(), cursor);
    if let Err(err) = save_meta(index_dir, &meta) {
        crate::diag::log_warn("meta", format!("持久化 USN 游标失败（{volume}）: {err:#}"));
    }
}

/// 打开索引前校验 schema 版本。不匹配就报明确错误、提示重建，不静默兼容。
/// 校验通过时把 meta 返回给调用方复用（省一次读盘）。
pub(crate) fn ensure_schema_version(index_dir: &Path) -> Result<IndexMeta> {
    let meta = load_meta(index_dir)?;
    if meta.schema_version != SCHEMA_VERSION {
        bail!(
            "索引 schema 版本是 {}，当前程序需要 {}——字段定义已升级，请重建索引\
             （托盘菜单或 CLI 的 `dowse index`）。",
            meta.schema_version,
            SCHEMA_VERSION
        );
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
pub fn inspect_index_meta(index_dir: &Path) -> Result<IndexMetaState> {
    let path = meta_path(index_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(IndexMetaState::Missing);
        }
        Err(err) => {
            return Err(err).with_context(|| {
                format!(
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
    Ok(IndexMetaState::Valid(meta.roots))
}

/// 判断两个根目录路径在归一后是否指向同一个目录。
///
/// 两端统一先走 `best_effort_normalize`（展开 Windows 8.3 短名、剥除 `\\?\`
/// 扩展前缀），Windows 下再按 ASCII 大小写不敏感比对，避免 `D:\Docs` 与 `\\?\d:\docs`
/// 被误判成两个不同根目录。
pub fn same_root_path(a: &Path, b: &Path) -> bool {
    let norm_a = best_effort_normalize(a);
    let norm_b = best_effort_normalize(b);
    #[cfg(windows)]
    {
        norm_a
            .to_string_lossy()
            .eq_ignore_ascii_case(&norm_b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        norm_a == norm_b
    }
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
/// 嵌套。这里对 `candidate` 和每一个 `existing` 都跑同一套 [`best_effort_normalize`]，
/// 把两侧拉到同一种拼法再比较；报错文案仍然用 `root`/`candidate` 的原始值，
/// 不把内部的归一形态暴露给用户。
pub(crate) fn assert_no_root_nesting(existing: &[PathBuf], candidate: &Path) -> Result<()> {
    let candidate_norm = best_effort_normalize(candidate);
    for root in existing {
        let root_norm = best_effort_normalize(root);
        if root_norm == candidate_norm {
            bail!("目录 {} 已经是索引根，不用重复添加", candidate.display());
        }
        if candidate_norm.starts_with(&root_norm) {
            bail!(
                "目录 {} 是已有根 {} 的子目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            );
        }
        if root_norm.starts_with(&candidate_norm) {
            bail!(
                "目录 {} 是已有根 {} 的父目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            );
        }
    }
    Ok(())
}

/// 把一个新根追加进 meta.json 的 roots 列表，其余字段（schema_version/
/// usn_cursors）原样保留。调用方（`roots::add_root_with_progress`）必须先
/// 完成目录树 upsert、再调这个函数——顺序不能反：设计文档"边界与失败"一节
/// 要求半路崩溃不留幽灵根，只有 upsert 完成后才写 meta 才能保证这一点
/// （半程崩溃时根本还没走到这一步，索引里那些孤儿文档由对账新增的孤儿
/// 清理规则兜底清掉）。
pub(crate) fn append_root(index_dir: &Path, root: &Path) -> Result<()> {
    let mut meta = load_meta(index_dir)?;
    assert_no_root_nesting(&meta.roots, root)?;
    meta.roots.push(root.to_path_buf());
    save_meta(index_dir, &meta)
}

/// 候选根是否已经**精确**注册过（按 [`best_effort_normalize`] 归一后跟某个已有根
/// 相等）。增量补扫单个根（`roots::index_root_incremental`）的幂等语义要用它把
/// "精确重复"从"父子嵌套"里单独拎出来：重复补扫一个已注册的根要放行（先删后加
/// 天然幂等），但仍要挡住跟别的根形成的嵌套。用归一比较而不是裸字符串相等——
/// 全量重建存的是未 canonicalize 的原始路径、`add_root`/本入口存的是 canonicalize
/// 过的路径，两种拼法要先拉到一起才比得对（同 [`assert_no_root_nesting`]）。
pub(crate) fn is_root_registered(existing: &[PathBuf], candidate: &Path) -> bool {
    let candidate_norm = best_effort_normalize(candidate);
    existing
        .iter()
        .any(|r| best_effort_normalize(r) == candidate_norm)
}

/// 同 [`assert_no_root_nesting`]，但**允许**候选跟某个已有根完全相同——增量补扫
/// 单个根的幂等入口要求"重复补扫一个已注册的根"放行，只挡住真正的父子嵌套
/// （那会让 `delete_tree` 的前缀圈选删除和对账的孤儿清理语义变成泥潭，见
/// [`assert_no_root_nesting`] 的文档）。归一口径、报错文案都跟它一致。
pub(crate) fn assert_no_root_nesting_allow_exact(
    existing: &[PathBuf],
    candidate: &Path,
) -> Result<()> {
    let candidate_norm = best_effort_normalize(candidate);
    for root in existing {
        let root_norm = best_effort_normalize(root);
        if root_norm == candidate_norm {
            // 精确重复：放行，交给上层做幂等重扫。
            continue;
        }
        if candidate_norm.starts_with(&root_norm) {
            bail!(
                "目录 {} 是已有根 {} 的子目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            );
        }
        if root_norm.starts_with(&candidate_norm) {
            bail!(
                "目录 {} 是已有根 {} 的父目录，不允许嵌套添加",
                candidate.display(),
                root.display()
            );
        }
    }
    Ok(())
}

/// 增量补扫单个新根（`roots::index_root_incremental`）收尾时的一次性 meta 落盘：
/// 确保新根在 roots 里（已经注册过就不重复追加——幂等重扫会走到这里），并为它
/// 所在的卷补上 USN 游标基线，同时可选地更新该根的 [`RootOptions`]。
pub(crate) fn register_root_with_cursors_and_options(
    index_dir: &Path,
    root: &Path,
    usn_cursors: HashMap<VolumeKey, UsnCursor>,
    opts: Option<RootOptions>,
) -> Result<()> {
    let mut meta = load_meta(index_dir)?;
    if !is_root_registered(&meta.roots, root) {
        meta.roots.push(root.to_path_buf());
    }
    if let Some(opts) = opts {
        meta.set_options_for_root(root, opts);
    }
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

/// 为已注册的根目录更新独立策略（`.gitignore` / OCR 开关）并原子落盘至 `meta.json`。
pub fn set_root_options(index_dir: &Path, root: &Path, opts: RootOptions) -> Result<()> {
    let mut meta = ensure_schema_version(index_dir)?;
    let Some(matched) = meta.roots.iter().find(|r| same_root_path(r, root)).cloned() else {
        bail!("目录 {} 不是已注册的索引根", root.display());
    };
    meta.set_options_for_root(&matched, opts);
    save_meta(index_dir, &meta)
}

/// 把一个根从 meta.json 的 roots 列表里移除，其余字段原样保留。不存在的根
/// 直接报错（调用方应该先用 `registered_roots` 确认这个根确实注册过，避免
/// 手误传错路径时静默什么都不做）。
///
/// 调用方（`roots::remove_root`）必须先调这个函数、再删文档——顺序同样不能
/// 反：设计文档要求半路崩溃时残留文档由"不属于任何注册根就删"的对账规则
/// 兜底，这要求 meta 先于文档删除完成落盘。
pub(crate) fn remove_root_from_meta(index_dir: &Path, root: &Path) -> Result<()> {
    let mut meta = load_meta(index_dir)?;
    let before = meta.roots.len();
    meta.roots.retain(|r| r != root);
    if meta.roots.len() == before {
        bail!("目录 {} 不是已注册的索引根", root.display());
    }
    meta.root_options
        .retain(|k, _| !same_root_path(Path::new(k), root));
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
        assert_eq!(meta.roots, vec![target_dir.path().to_path_buf()]);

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
        assert_eq!(meta.roots, vec![target_dir.path().to_path_buf()]);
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
            vec![target_dir.path().to_path_buf(), second.path().to_path_buf()],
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
            vec![target_dir.path().to_path_buf()],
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
            IndexMetaState::Valid(vec![target_dir.path().to_path_buf()])
        );

        save_meta(
            index_dir.path(),
            &IndexMeta {
                schema_version: SCHEMA_VERSION - 1,
                roots: vec![target_dir.path().to_path_buf()],
                usn_cursors: HashMap::new(),
                active_generation: None,
                root_options: HashMap::new(),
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
}
