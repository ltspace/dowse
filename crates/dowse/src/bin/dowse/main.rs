#[macro_use]
#[path = "../../tr.rs"]
mod tr;

mod cli_lang;
mod mcp;
mod progress;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use clap::{ArgAction, CommandFactory, FromArgMatches, Parser, Subcommand};
use dowse::i18n::{Lang, lang, set_lang, tr_str};
use dowse::{
    DEFAULT_WORKERS, IndexRules, IndexUpdater, InspectOptions, OcrPipeline, PathAvailability,
    RootOptions, RulePreset, SearchFilters, Searcher, SortMode, WatchProgress, builtin_presets,
    display_path, drain_ocr_queue_with_progress, export_preset_to_file, find_builtin_preset,
    follow_moved_drives, index_root_incremental_with_options_and_progress, index_status,
    inspect_dir_with_progress, load_preset_from_file, load_rules, merge_rules, path_availability,
    rebuild_all_roots_with_progress, rebuild_index_with_options_and_progress, reconcile_orphans,
    reconcile_with_progress, registered_roots, remove_root, root_options_for, save_rules,
    set_root_options, watch_roots_auto,
};
use progress::Progress;
use rmcp::ServiceExt;
use rmcp::transport::stdio;

#[derive(Parser)]
#[command(name = "dowse", about = "探水杖：Windows 本地全盘搜索", version)]
struct Cli {
    /// 界面语言（zh / en / fr）；不传则看环境变量 DOWSE_LANG，再看系统界面语言
    // 实际取值由 `cli_lang::resolve` 在解析前完成（帮助文案本身也要用对语言），
    // 这里声明只为进帮助、并让 clap 校验取值。
    #[arg(long, global = true, value_name = "LANG", value_parser = ["zh", "en", "fr"])]
    lang: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 全量重建索引
    Index {
        /// 要索引的目录
        dir: PathBuf,
        /// 覆写该根目录是否尊重 .gitignore（true/false，不传则跟随全局规则）
        #[arg(long, action = ArgAction::Set)]
        gitignore: Option<bool>,
        /// 覆写该根目录是否启用图片与扫描件 PDF 离线 OCR（true/false，默认开启）
        #[arg(long, action = ArgAction::Set)]
        ocr: Option<bool>,
        /// 是否读取该根目录下视频里的字幕和 MP3 的标签（true/false，默认关闭）
        #[arg(long, action = ArgAction::Set)]
        media_text: Option<bool>,
        /// 确认覆盖已有多根目录全局索引或允许将临时目录写入全局索引
        #[arg(long)]
        force: bool,
    },
    /// 增量补扫：往已有索引里再加一个根目录，只索引这个新目录，不动其它已注册的根
    /// （对比 `index` 会删掉整个索引从头重建）
    Add {
        /// 要新增并索引的目录
        dir: PathBuf,
        /// 覆写该根目录是否尊重 .gitignore（true/false，不传则跟随全局规则）
        #[arg(long, action = ArgAction::Set)]
        gitignore: Option<bool>,
        /// 覆写该根目录是否启用图片与扫描件 PDF 离线 OCR（true/false，默认开启）
        #[arg(long, action = ArgAction::Set)]
        ocr: Option<bool>,
        /// 是否读取该根目录下视频里的字幕和 MP3 的标签（true/false，默认关闭）
        #[arg(long, action = ArgAction::Set)]
        media_text: Option<bool>,
    },
    /// 干跑体检：只扫目录元数据，不读内容、不跑 OCR，秒级预估即将收录规模与大户目录/文件
    Inspect {
        /// 要体检的目录
        dir: PathBuf,
        /// 预演时是否尊重 .gitignore（true/false，不传则沿用当前规则）
        #[arg(long, action = ArgAction::Set)]
        gitignore: Option<bool>,
        /// 预演时是否启用图片 OCR（true/false，默认开启）
        #[arg(long, action = ArgAction::Set)]
        ocr: Option<bool>,
        /// Top N 大户目录与最大文件展示条数
        #[arg(long, default_value_t = 5)]
        top: usize,
        /// 以 JSON 格式输出完整体检报告
        #[arg(long)]
        json: bool,
    },
    /// 查看或修改各已注册根目录的独立策略（.gitignore / 离线 OCR 开关）
    Roots {
        #[command(subcommand)]
        action: RootsAction,
    },
    /// 搜索已建好的索引
    Search {
        /// 查询词，支持空格/逗号分隔多标签（AND）和 "短语"。还支持内联操作符：
        /// text:关键词 / content:关键词（仅匹配正文或图片 OCR 文字）、path:关键词（按路径）、
        /// mtime:>2026-01-01 / mtime:<=2026-07（按修改日期，比较符 > >= < <=，日期 YYYY-MM-DD 或 YYYY-MM）、
        /// size:>10mb / size:<500kb（按体积，单位 kb/mb/gb）、大写 OR 分组（组内为 AND）、
        /// -词 或 NOT 词 排除；带空格的操作数加引号，如 text:"dark mode" 或 path:"我的 文档"
        query: Vec<String>,
        /// 最多返回几条
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: usize,
        /// 只保留这些扩展名的结果（不含点，逗号分隔，如 md,pdf,txt）
        #[arg(long, value_delimiter = ',')]
        ext: Vec<String>,
        /// 排除这些扩展名的结果（不含点，逗号分隔，如 csv,log,json）
        #[arg(long = "exclude-ext", value_delimiter = ',')]
        exclude_ext: Vec<String>,
        /// 排序方式：relevance（默认）/ mtime_desc / mtime_asc / size_desc
        #[arg(long)]
        sort: Option<String>,
    },
    /// 查看索引概况：位置、文档总数、落盘体积、已注册根目录、最近更新时间、当前规则
    Status,
    /// 查看、修改或导入/导出索引规则（含内置工作区预设）
    Rules {
        #[command(subcommand)]
        action: RulesAction,
    },
    /// 前台运行文件监听，实时打印收到的事件和防抖后提交的批次（调试用），Ctrl+C 退出
    Watch {
        /// 要监听的目录；不给就用上次建索引时注册的根目录
        dir: Option<PathBuf>,
    },
    /// 启动只读 MCP server（stdio 传输），把本地索引暴露给 AI agent
    ///
    /// 例：`claude mcp add --scope user dowse -- dowse mcp`
    Mcp,
}

/// `dowse roots` 的子动作：查看或调整各个已注册根目录的独立策略。
#[derive(Subcommand)]
enum RootsAction {
    /// 列出所有已注册根目录及其当前生效策略
    List,
    /// 更新指定已注册根目录的 `.gitignore` / 离线 OCR / 媒体文字开关
    Set {
        /// 已注册的根目录路径
        dir: PathBuf,
        /// 是否尊重 .gitignore（true/false）
        #[arg(long, action = ArgAction::Set)]
        gitignore: Option<bool>,
        /// 是否启用离线 OCR（true/false）
        #[arg(long, action = ArgAction::Set)]
        ocr: Option<bool>,
        /// 是否读取该根目录下视频里的字幕和 MP3 的标签（true/false，默认关闭）
        #[arg(long, action = ArgAction::Set)]
        media_text: Option<bool>,
        /// 更新策略后立即对该根目录跑一次增量对账（清理被关停的 OCR 图片或补入新放行文件）
        #[arg(long)]
        reconcile: bool,
    },
    /// 从索引中移除指定的已注册根目录（清理其全部已收录文档与关联策略；目录已从磁盘删除时也可移除）
    Remove {
        /// 要移除的已注册根目录路径
        dir: PathBuf,
    },
    /// 对指定根目录（省略时对全部已注册且仍存在的根目录）执行一次增量对账，追平离线期间的新增/修改/删除文件
    Reconcile {
        /// 可选：仅对账指定已注册根目录；省略则依次对账全部已注册根目录
        dir: Option<PathBuf>,
    },
    /// 从零重建全部已注册根目录（升级后索引版本不符或索引损坏时用），保留各根策略；
    /// 离线目录保留注册，中途中断不影响原有配置
    Rebuild,
}

/// `dowse rules` 的子动作：查看、修改规则、套用内置预设或导入/导出 JSON。
#[derive(Subcommand)]
enum RulesAction {
    /// 打印当前生效的索引规则
    Show,
    /// 修改索引规则（改完需要重建索引才完全生效）。只给出的项被改动，未给出的
    /// 项保持原值；列表类选项按"整体替换"语义处理。
    Set {
        /// 排除目录名列表（逗号分隔），整体替换现有列表
        #[arg(long, value_delimiter = ',')]
        exclude: Option<Vec<String>>,
        /// 排除扩展名列表（逗号分隔，不含点，如 csv,tsv,log），整体替换现有列表
        #[arg(long = "exclude-ext", value_delimiter = ',')]
        exclude_ext: Option<Vec<String>>,
        /// 全局忽略模式列表（逗号分隔，兼容 .gitignore 语法，如 *.min.js,Cargo.lock），整体替换现有列表
        #[arg(long = "ignore-pattern", value_delimiter = ',')]
        ignore_pattern: Option<Vec<String>>,
        /// 追加的文本扩展名列表（逗号分隔，不含点），整体替换现有列表
        #[arg(long = "add-ext", value_delimiter = ',')]
        add_ext: Option<Vec<String>>,
        /// 单文件体积上限（MB）
        #[arg(long = "max-file-mb")]
        max_file_mb: Option<u64>,
        /// 纯文本/代码/数据文件的独立体积上限（MB；传 0 清空并跟随单文件上限）
        #[arg(long = "max-text-file-mb")]
        max_text_file_mb: Option<u64>,
        /// 超限纯文本/代码/数据文件仅索引开头多少 KB（默认 32；传 0 关闭头部截取、直接跳过）
        #[arg(long = "head-only-text-kb")]
        head_only_text_kb: Option<u64>,
        /// 同步目录时每隔多少分钟保存一次进度（默认 5；传 0 只在最后保存）
        #[arg(long = "save-every-min")]
        save_every_min: Option<u64>,
        /// 同时读几个文件（默认 0，按 CPU 和硬盘类型自动决定；传 1 逐个读）
        #[arg(long = "read-threads")]
        read_threads: Option<u64>,
        /// 是否跳过未下载到本地的云盘占位文件（true/false）
        #[arg(long = "skip-cloud", action = ArgAction::Set)]
        skip_cloud: Option<bool>,
        /// 是否尊重 .gitignore 规则（true/false；.dowseignore 始终生效）
        #[arg(long = "respect-gitignore", action = ArgAction::Set)]
        respect_gitignore: Option<bool>,
    },
    /// 查看或套用内置规则预设
    Preset {
        #[command(subcommand)]
        action: PresetAction,
    },
    /// 将当前规则导出为可分享的 JSON 预设文件
    Export {
        /// 导出的 JSON 文件路径
        file: PathBuf,
        /// 写入预设文件的名称（默认取文件名）
        #[arg(long)]
        name: Option<String>,
        /// 写入预设文件的场景说明
        #[arg(long)]
        description: Option<String>,
    },
    /// 从 JSON 预设文件（或裸 rules.json）导入规则
    Import {
        /// 要导入的 JSON 文件路径
        file: PathBuf,
        /// 以增量合并（并集）方式导入列表类规则，而非整份覆盖
        #[arg(long)]
        merge: bool,
    },
}

/// `dowse rules preset` 的子动作。
#[derive(Subcommand)]
enum PresetAction {
    /// 列出全部内置规则预设
    List,
    /// 查看指定内置预设的完整内容
    Show {
        /// 预设名称（如 code-workspace / docs-archive / hybrid / minimal-clean）
        name: String,
    },
    /// 套用指定的内置预设到当前索引规则
    Apply {
        /// 预设名称（如 code-workspace / docs-archive / hybrid / minimal-clean）
        name: String,
        /// 与当前规则的列表项合并（并集），而非整份覆盖
        #[arg(long)]
        merge: bool,
    },
}

/// CLI 遇到桌面端或 `dowse watch` 持有排他写入锁时的统一提示文案（绝不误导去跑 `dowse index`）。
fn writer_lock_busy_hint() -> &'static str {
    tr_str(
        "索引写入锁正被后台常驻 dowse-app 或 dowse watch 占用；请通过桌面端设置操作，或先关闭后台监听进程后重试",
    )
}

/// 默认数据目录 `%LOCALAPPDATA%\dowse\data`，存放 `config.json`（及未自定义存储目录时的
/// 默认索引）。
fn default_data_dir() -> Result<PathBuf> {
    let dirs =
        directories::ProjectDirs::from("", "", "dowse").context(tr_str("拿不到用户数据目录"))?;
    Ok(dirs.data_local_dir().to_path_buf())
}

fn parse_non_empty_index_dir_env(raw: Option<&str>) -> Option<PathBuf> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// 读取非空白的 `DOWSE_INDEX_DIR` 环境变量；未设置或设为空串/纯空白时一律视作 `None`。
fn non_empty_index_dir_env() -> Option<PathBuf> {
    let raw = std::env::var("DOWSE_INDEX_DIR").ok();
    parse_non_empty_index_dir_env(raw.as_deref())
}

/// 索引目录解析顺序：
/// 1. 非空 `DOWSE_INDEX_DIR` 环境变量（测试/CI 逃生舱，刻意不写进 `--help`）；
/// 2. `%LOCALAPPDATA%\dowse\data\config.json` 中桌面端配置的 `storage_dir`（`<storage_dir>\index`）；
/// 3. 默认 `%LOCALAPPDATA%\dowse\data\index`。
fn index_dir() -> Result<PathBuf> {
    if let Some(dir) = non_empty_index_dir_env() {
        return Ok(dir);
    }
    dowse::try_resolve_index_dir(&default_data_dir()?)
}

fn has_index_dir_env_override() -> bool {
    non_empty_index_dir_env().is_some()
}

fn is_effective_index_dir_override(
    has_non_empty_env: bool,
    resolved_idx: &Path,
    configured_global_idx: Option<&Path>,
) -> bool {
    if !has_non_empty_env {
        return false;
    }
    let Some(global_idx) = configured_global_idx else {
        return false;
    };
    !dowse::same_root_path(resolved_idx, global_idx)
}

/// 判断当前是否通过 `DOWSE_INDEX_DIR` 真正隔离到了非本机全局索引的目录：
/// - 未设置或设为空白 → `false`；
/// - 虽设置了 `DOWSE_INDEX_DIR`，但目标路径与本机配置的全局默认索引目录相同 → `false`（仍执行全局保护）。
fn has_effective_index_dir_override(resolved_idx: &Path) -> bool {
    if !has_index_dir_env_override() {
        return false;
    }
    let global_idx = default_data_dir()
        .ok()
        .and_then(|data_dir| dowse::try_resolve_index_dir(&data_dir).ok());
    is_effective_index_dir_override(true, resolved_idx, global_idx.as_deref())
}

fn is_lock_busy_error(err: &anyhow::Error) -> bool {
    dowse::is_writer_lock_busy(err)
        || err.chain().any(|cause| {
            let msg = cause.to_string();
            msg.contains("LockBusy") || msg.contains("Failed to acquire Lockfile")
        })
}

fn annotate_if_writer_lock_busy(err: anyhow::Error) -> anyhow::Error {
    if is_lock_busy_error(&err) {
        err.context(writer_lock_busy_hint())
    } else {
        err
    }
}

fn open_cli_updater(index_dir: &Path) -> Result<IndexUpdater> {
    IndexUpdater::open(index_dir).map_err(|err| {
        if is_lock_busy_error(&err) {
            err.context(writer_lock_busy_hint())
        } else {
            err.context(tr_str("打不开索引写入端，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))
        }
    })
}

fn normalize_guard_path(path: &Path) -> String {
    let raw = display_path(&path.to_string_lossy());
    let mut normalized = raw.replace('/', "\\");
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn is_same_or_inside_path(target: &Path, base: &Path) -> bool {
    let target_canon = target
        .canonicalize()
        .unwrap_or_else(|_| target.to_path_buf());
    let base_canon = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let t = normalize_guard_path(&target_canon);
    let b = normalize_guard_path(&base_canon);
    if t == b {
        return true;
    }
    let sep = if b.ends_with('\\') { "" } else { "\\" };
    t.starts_with(&format!("{b}{sep}"))
}

fn is_inside_temp_dir(target_dir: &Path, temp_dir: &Path) -> bool {
    is_same_or_inside_path(target_dir, temp_dir)
        || dowse::path_is_same_or_inside(target_dir, temp_dir)
}

/// 保护全局主力索引不被误覆盖：未通过有效 `DOWSE_INDEX_DIR` 隔离且未显式传 `--force` 时，
/// 1) 拒绝把系统临时目录（`%TEMP%` / `temp_dir`）内的测试目录写进全局索引；
/// 2) 当全局索引已注册 >= 2 个根目录时，拒绝用 `dowse index` 单目录重建清空其余根目录；
/// 3) 当全局索引已注册 1 个根目录且与目标目录不同时，拒绝无提示覆盖原根目录。
fn validate_global_index_overwrite(
    has_effective_override: bool,
    force: bool,
    target_dir: &Path,
    existing_roots: &[PathBuf],
    temp_dir: &Path,
) -> Result<()> {
    if has_effective_override || force {
        return Ok(());
    }
    if is_inside_temp_dir(target_dir, temp_dir) {
        anyhow::bail!(tr!(
            "拒绝将临时目录写入全局 Dowse 索引：{}\n测试或沙箱请显式设置环境变量 DOWSE_INDEX_DIR=<隔离索引目录>；\n如确实要写入全局索引，请追加 --force。",
            display_path(&target_dir.to_string_lossy())
        ));
    }
    if existing_roots.len() >= 2 {
        let shown = display_path(&target_dir.to_string_lossy());
        anyhow::bail!(tr!(
            "拒绝覆盖全局多根目录索引：当前全局索引已注册 {} 个目录，执行 `dowse index` 会清空其余全部目录，仅保留 `{}`。\n新增目录请用：dowse add \"{}\"\n增量对账请用：dowse roots reconcile\n重建全部已注册目录（含版本升级后）请用：dowse roots rebuild\n隔离测试请设置：DOWSE_INDEX_DIR=<隔离索引目录>\n如确实要清空并重建全局索引，请追加 --force。",
            existing_roots.len(),
            shown,
            shown
        ));
    }
    if existing_roots.len() == 1 && !dowse::same_root_path(&existing_roots[0], target_dir) {
        let existing_shown = display_path(&existing_roots[0].to_string_lossy());
        let shown = display_path(&target_dir.to_string_lossy());
        anyhow::bail!(tr!(
            "拒绝覆盖全局索引已有根目录：当前全局索引已注册 `{existing_shown}`，执行 `dowse index` 会清空原目录并替换为 `{shown}`。\n新增目录请用：dowse add \"{shown}\"\n增量对账请用：dowse roots reconcile\n重建全部已注册目录（含版本升级后）请用：dowse roots rebuild\n隔离测试请设置：DOWSE_INDEX_DIR=<隔离索引目录>\n如确实要覆盖并重建全局索引，请追加 --force。"
        ));
    }
    Ok(())
}

fn guard_global_index_command(
    has_effective_override: bool,
    force: bool,
    idx_dir: &Path,
    target_dir: &Path,
    temp_dir: &Path,
) -> Result<()> {
    if has_effective_override || force {
        return Ok(());
    }
    let existing_roots = dowse::recoverable_roots_from_meta(idx_dir)?.unwrap_or_default();
    validate_global_index_overwrite(false, false, target_dir, &existing_roots, temp_dir)
}

fn validate_global_add_root(
    has_effective_override: bool,
    target_dir: &Path,
    temp_dir: &Path,
) -> Result<()> {
    if has_effective_override {
        return Ok(());
    }
    if is_inside_temp_dir(target_dir, temp_dir) {
        anyhow::bail!(tr!(
            "拒绝将临时目录写入全局 Dowse 索引：{}\n测试或沙箱请显式设置环境变量 DOWSE_INDEX_DIR=<隔离索引目录>。",
            display_path(&target_dir.to_string_lossy())
        ));
    }
    Ok(())
}

fn validate_global_watch_target(
    has_effective_override: bool,
    idx_dir: &Path,
    canon_target: &Path,
) -> Result<()> {
    if has_effective_override {
        return Ok(());
    }
    if let Some(roots) = dowse::recoverable_roots_from_meta(idx_dir)?
        && !roots.is_empty()
        && !roots.iter().any(|r| dowse::same_root_path(r, canon_target))
    {
        let shown = display_path(&canon_target.to_string_lossy());
        anyhow::bail!(tr!(
            "拒绝在未设置隔离 DOWSE_INDEX_DIR 时对未注册目录启动全局 `dowse watch`：{shown}\n如需将其加入全局索引，请先执行：dowse add \"{shown}\"\n如为临时目录调试或隔离测试，请设置：DOWSE_INDEX_DIR=<隔离索引目录>"
        ));
    }
    Ok(())
}

fn validate_cli_search_limit(limit: usize) -> Result<()> {
    if limit == 0 {
        anyhow::bail!(tr_str("limit (-n) 必须大于 0"));
    }
    Ok(())
}

fn main() -> Result<()> {
    dowse::install_quiet_extract_panic_hook();
    set_lang(cli_lang::resolve(
        std::env::args_os().skip(1),
        std::env::var("DOWSE_LANG").ok().as_deref(),
    ));
    let matches = cli_lang::localize(Cli::command(), lang()).get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());

    match cli.command {
        Command::Index {
            dir,
            gitignore,
            ocr,
            media_text,
            force,
        } => {
            let dir = dir.canonicalize().context(tr_str("目标目录不存在"))?;
            let idx_dir = index_dir()?;
            guard_global_index_command(
                has_effective_index_dir_override(&idx_dir),
                force,
                &idx_dir,
                &dir,
                &std::env::temp_dir(),
            )?;
            let root_opts = RootOptions {
                respect_gitignore: gitignore,
                ocr_enabled: ocr,
                media_text_enabled: media_text,
            };
            println!("{}", tr!("索引目标: {}", dir.display()));
            if root_opts != RootOptions::default() {
                let rules = load_rules(&idx_dir);
                println!(
                    "{}",
                    tr!(
                        "根目录策略: .gitignore={}, 离线 OCR={}, 媒体文字={}",
                        flag_cn(root_opts.effective_respect_gitignore(&rules)),
                        flag_cn(root_opts.effective_ocr_enabled()),
                        flag_cn(root_opts.effective_media_text_enabled())
                    )
                );
            }
            let progress = Progress::start(tr_str("扫描文件"));
            let stats = rebuild_index_with_options_and_progress(&idx_dir, &dir, root_opts, |p| {
                progress.on_index(p)
            })
            .map_err(annotate_if_writer_lock_busy)?;
            drop(progress);
            if stats.skipped_oversize > 0 {
                println!(
                    "{}",
                    tr!(
                        "完成: 收录 {} 个文件, 跳过 {} 个（其中 {} 个因体积超限）, 用时 {:.1}s",
                        stats.indexed,
                        stats.skipped,
                        stats.skipped_oversize,
                        stats.seconds
                    )
                );
            } else {
                println!(
                    "{}",
                    tr!(
                        "完成: 收录 {} 个文件, 跳过 {} 个, 用时 {:.1}s",
                        stats.indexed,
                        stats.skipped,
                        stats.seconds
                    )
                );
            }

            // 文本先行可搜之后，紧接着把 OCR 队列同步跑完——`dowse index` 是一次性
            // 命令，用户期望它退出时索引就是完整状态，而不是留一堆图片"回头再说"
            // （常驻的托盘程序不需要这一步，图片交给后台 worker 池慢慢消化）。
            if root_opts.effective_ocr_enabled() {
                run_ocr(&idx_dir)?;
            }
        }
        Command::Search {
            query,
            limit,
            ext,
            exclude_ext,
            sort,
        } => {
            let query_str = query.join(" ");
            if query_str.trim().is_empty() {
                anyhow::bail!(tr_str("查询词不能为空，用法：dowse search <词> [更多词…]"));
            }
            validate_cli_search_limit(limit)?;
            let searcher = Searcher::open(&index_dir()?)?;
            let sort_mode = SortMode::parse(sort.as_deref());
            // SortMode::parse 对未知值静默回退到相关性排序（其契约被浮窗等前端共用，
            // 不能改）。CLI 这层补一句提示：用户显式给了 --sort、却落回了默认档，且给
            // 的又不是 "relevance" 本身，说明这个值没被识别，别让用户以为标志生效了。
            if let Some(raw) = sort.as_deref()
                && sort_mode == SortMode::Relevance
                && raw != "relevance"
            {
                eprintln!("{}", tr!("未知的排序方式 \"{raw}\"，已回退到相关性排序。"));
            }
            // clap 的 value_delimiter 已经按逗号拆好；清洗规则（剔空串/trim/小写）
            // 抽到 clean_ext_tokens 里跟 MCP 那条入口共用，见其文档说明。空列表表示不过滤。
            let ext_tokens = clean_ext_tokens(ext.iter().map(String::as_str));
            let ext_refs: Vec<&str> = ext_tokens.iter().map(String::as_str).collect();
            let ext_group = (!ext_refs.is_empty()).then_some(ext_refs.as_slice());
            let exclude_tokens = clean_ext_tokens(exclude_ext.iter().map(String::as_str));
            let exclude_refs: Vec<&str> = exclude_tokens.iter().map(String::as_str).collect();
            let exclude_exts = (!exclude_refs.is_empty()).then_some(exclude_refs.as_slice());

            let page = searcher.search_paged_with_filters(
                &query_str,
                limit,
                0,
                sort_mode,
                SearchFilters {
                    ext_group,
                    exclude_exts,
                    path_prefix: None,
                    exclude_paths: None,
                },
            )?;
            let hits = page.hits;

            if hits.is_empty() {
                println!(
                    "{}",
                    tr!("没搜到。索引里共 {} 篇文档。", searcher.num_docs())
                );
                return Ok(());
            }
            for hit in &hits {
                let loc_suffix = match (hit.first_line, hit.first_page) {
                    (Some(line), _) => format!(":{line}"),
                    (None, Some(page)) => format!(" (p.{page})"),
                    (None, None) => String::new(),
                };
                // 只有相关性排序下 BM25 分数才有意义；按 mtime/size 排时分数固定为 0，
                // 展示它会误导，所以这两档不打分数。
                if sort_mode == SortMode::Relevance {
                    println!(
                        "\x1b[36m{}{}\x1b[0m  (score {:.2})",
                        hit.path, loc_suffix, hit.score
                    );
                } else {
                    println!("\x1b[36m{}{}\x1b[0m", hit.path, loc_suffix);
                }
                println!("  {}", render_snippet(&hit.snippet, &hit.highlighted));
            }
        }
        Command::Add {
            dir,
            gitignore,
            ocr,
            media_text,
        } => {
            let opts = RootOptions {
                respect_gitignore: gitignore,
                ocr_enabled: ocr,
                media_text_enabled: media_text,
            };
            add_root_cmd(dir, (opts != RootOptions::default()).then_some(opts))?
        }
        Command::Inspect {
            dir,
            gitignore,
            ocr,
            top,
            json,
        } => inspect_cmd(dir, gitignore, ocr, top, json)?,
        Command::Roots { action } => roots_cmd(action)?,
        Command::Status => status()?,
        Command::Rules { action } => rules_cmd(action)?,
        Command::Watch { dir } => watch(dir)?,
        Command::Mcp => run_mcp()?,
    }
    Ok(())
}

/// `dowse add`：增量补扫，往已有索引里再加一个根目录。只索引这个新目录、把它
/// 追加进已注册根列表，索引里其它根的文档原样保留（对比 `dowse index` 会删掉整个
/// 索引从头重建）。报告风格跟 `dowse index` 保持一致。
fn add_root_cmd(dir: PathBuf, root_opts: Option<RootOptions>) -> Result<()> {
    let index = index_dir()?;
    let dir = dir.canonicalize().context(tr_str("目标目录不存在"))?;
    validate_global_add_root(
        has_effective_index_dir_override(&index),
        &dir,
        &std::env::temp_dir(),
    )?;
    println!(
        "{}",
        tr!("增量补扫新根: {}", display_path(&dir.to_string_lossy()))
    );
    if let Some(opts) = root_opts {
        let rules = load_rules(&index);
        println!(
            "{}",
            tr!(
                "根目录策略: .gitignore={}, 离线 OCR={}, 媒体文字={}",
                flag_cn(opts.effective_respect_gitignore(&rules)),
                flag_cn(opts.effective_ocr_enabled()),
                flag_cn(opts.effective_media_text_enabled())
            )
        );
    }

    // 补扫复用一个现开的写入端；下面 drain_ocr_queue 会自己开一个写入端，一个索引
    // 同一时刻只能有一个 IndexWriter，所以补扫用完必须先 drop 掉再去跑 OCR。
    let mut updater = open_cli_updater(&index)?;
    let progress = Progress::start(tr_str("扫描文件"));
    let stats = index_root_incremental_with_options_and_progress(
        &index,
        &dir,
        root_opts,
        &mut updater,
        |p| progress.on_index(p),
    )?;
    drop(progress);
    drop(updater);

    if stats.skipped_oversize > 0 {
        println!(
            "{}",
            tr!(
                "完成: 新增收录 {} 个文件, 跳过 {} 个（其中 {} 个因体积超限）, 用时 {:.1}s",
                stats.indexed,
                stats.skipped,
                stats.skipped_oversize,
                stats.seconds
            )
        );
    } else {
        println!(
            "{}",
            tr!(
                "完成: 新增收录 {} 个文件, 跳过 {} 个, 用时 {:.1}s",
                stats.indexed,
                stats.skipped,
                stats.seconds
            )
        );
    }

    // 跟 `dowse index` 一样，若该根开启 OCR，把新增图片 OCR 同步跑完。
    let effective_ocr = root_options_for(&index, &dir)
        .map(|o| o.effective_ocr_enabled())
        .unwrap_or(true);
    if effective_ocr {
        run_ocr(&index)?;
    }
    Ok(())
}

/// 同步跑完 OCR 队列（带进度）并打印结果。
fn run_ocr(index: &Path) -> Result<()> {
    let label = tr_str("OCR 识别图片");
    let progress = Progress::start(label);
    let stats = drain_ocr_queue_with_progress(index, DEFAULT_WORKERS, |done, total| {
        progress.set(label, done, Some(total), Path::new(""));
    })
    .map_err(annotate_if_writer_lock_busy)?;
    drop(progress);
    print_ocr_stats(stats);
    Ok(())
}

fn print_ocr_stats(ocr_stats: dowse::OcrDrainStats) {
    if !ocr_stats.available {
        println!(
            "{}",
            tr_str("未检测到可用的 OCR 语言包，跳过图片文字识别（截图/图片文字不会被索引）。")
        );
    } else if ocr_stats.failed > 0 {
        println!(
            "{}",
            tr!(
                "OCR 完成: 识别 {} 张图片，{} 张失败",
                ocr_stats.processed,
                ocr_stats.failed
            )
        );
    } else if ocr_stats.processed > 0 {
        println!("{}", tr!("OCR 完成: 识别 {} 张图片", ocr_stats.processed));
    }
    if ocr_stats.remaining > 0 {
        println!(
            "{}",
            tr!(
                "还有 {} 张图片待识别，由桌面应用或 `dowse watch` 在后台继续处理。",
                ocr_stats.remaining
            )
        );
    }
}

/// `dowse mcp`：只读 MCP server 是这个二进制里唯一需要异步运行时的子命令，
/// 所以只在这一条分支上起 tokio runtime，其它子命令继续走同步路径——
/// 没必要给整个 main 套 #[tokio::main]，那样会让所有子命令都背上 tokio 的初始化成本。
/// 用多线程 runtime：工具处理函数里调的是 dowse 的同步阻塞 I/O，
/// 单线程 runtime 下阻塞调用会卡住整个 server（stdio 收发都跑不动）。
fn run_mcp() -> Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context(tr_str("起 tokio runtime 失败"))?
        .block_on(run_mcp_async())
}

async fn run_mcp_async() -> Result<()> {
    let server = if let Some(dir) = non_empty_index_dir_env() {
        mcp::DowseMcpServer::new(dir)
    } else {
        // 运行时按次读取 config.json 解析 storage_dir：用户通过桌面端迁移索引目录后，
        // 常驻的 MCP 进程无需重启即可自动切到新位置（Issue #71）。
        mcp::DowseMcpServer::from_data_dir(default_data_dir()?)
    };
    // 工具返回给 agent 的文案（含库内错误）固定用中文，不随用户界面语言变化；
    // 启动失败/异常退出是给人看的，出错时先切回用户语言再取文案。
    let user_lang = lang();
    set_lang(Lang::Zh);
    let restore_lang = || set_lang(user_lang);
    let service = server
        .serve(stdio())
        .await
        .inspect_err(|_| restore_lang())
        .context(tr_str("MCP server 启动失败"))?;
    service
        .waiting()
        .await
        .inspect_err(|_| restore_lang())
        .context(tr_str("MCP server 异常退出"))?;
    Ok(())
}

/// `dowse status`：读一份只读索引概况打给用户——索引在哪、收了多少篇、
/// 占多大盘、注册了哪些根、最近一次更新在什么时候。
fn status() -> Result<()> {
    let dir = index_dir()?;
    let status =
        index_status(&dir).context(tr_str("读不到索引状态，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))?;

    println!("{}", tr!("索引位置: {}", dir.display()));
    println!("{}", tr!("文档总数: {}", status.num_docs));
    println!(
        "{}",
        tr!("落盘体积: {}", human_bytes(status.disk_size_bytes))
    );
    if let Some(t) = status.last_updated {
        // elapsed() 只在系统时钟回拨这种罕见情况会 Err，退化成"刚刚"即可。
        let ago = t
            .elapsed()
            .map(human_ago)
            .unwrap_or_else(|_| tr_str("刚刚").to_owned());
        println!("{}", tr!("最近更新: {ago}"));
    }
    if status.roots.is_empty() {
        println!("{}", tr_str("已注册根目录: (无)"));
    } else {
        println!("{}", tr_str("已注册根目录:"));
        for r in &status.roots {
            let opts = status.root_options.get(r).copied().unwrap_or_default();
            println!(
                "  {}  [.gitignore={}, OCR={}, {}={}]",
                display_path(&r.to_string_lossy()),
                flag_cn(opts.effective_respect_gitignore(&status.rules)),
                flag_cn(opts.effective_ocr_enabled()),
                tr_str("媒体文字"),
                flag_cn(opts.effective_media_text_enabled())
            );
        }
    }
    println!("{}", tr_str("索引规则:"));
    print_rules(&status.rules);
    Ok(())
}

fn flag_cn(enabled: bool) -> &'static str {
    if enabled {
        tr_str("开")
    } else {
        tr_str("关")
    }
}

/// `dowse inspect`：干跑体检，只扫元数据、不读正文、不跑 OCR。
fn inspect_cmd(
    dir: PathBuf,
    gitignore: Option<bool>,
    ocr: Option<bool>,
    top: usize,
    json: bool,
) -> Result<()> {
    let idx = index_dir()?;
    let rules = load_rules(&idx);
    let label = tr_str("体检目录");
    let progress = Progress::start(label);
    let report = inspect_dir_with_progress(
        &dir,
        &rules,
        &InspectOptions {
            respect_gitignore: gitignore,
            ocr_enabled: ocr,
            top_n: top,
        },
        |scanned, path| progress.set(label, scanned, None, path),
    )?;
    drop(progress);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!(
        "{}",
        tr!(
            "干跑体检: {}  (用时 {} ms)",
            display_path(&report.target_dir.to_string_lossy()),
            report.scan_ms
        )
    );
    println!(
        "{}",
        tr!(
            "生效预演策略: .gitignore={}, 离线 OCR={}, 超限纯文本={}",
            flag_cn(report.effective_respect_gitignore),
            flag_cn(report.effective_ocr_enabled),
            if report.head_only_text_kb == 0 {
                tr_str("直接跳过").to_string()
            } else {
                tr!("仅索前 {} KB", report.head_only_text_kb)
            }
        )
    );
    println!("{}", tr_str("\n预计收录:"));
    println!(
        "{}",
        tr!(
            "  纯文本/代码(全文): {} 个 ({})",
            report.text_files,
            human_bytes(report.text_bytes)
        )
    );
    if report.head_only_text_files > 0 {
        println!(
            "{}",
            tr!(
                "  超限纯文本(仅头部): {} 个 (原始 {})",
                report.head_only_text_files,
                human_bytes(report.head_only_text_bytes)
            )
        );
    }
    println!(
        "{}",
        tr!(
            "  文档(PDF/Office/ipynb): {} 个 ({})",
            report.doc_files,
            human_bytes(report.doc_bytes)
        )
    );
    println!(
        "{}",
        tr!(
            "  图片(待 OCR): {} 张 ({})",
            report.image_files,
            human_bytes(report.image_bytes)
        )
    );
    println!(
        "{}",
        tr!(
            "  视频/音频(仅名称): {} 个 ({})",
            report.media_files,
            human_bytes(report.media_bytes),
        )
    );
    println!(
        "{}",
        tr!(
            "  粗估索引体积: ~{}  |  预估 OCR 耗时: ~{} s",
            human_bytes(report.estimated_index_bytes),
            report.estimated_ocr_seconds
        )
    );

    println!("{}", tr_str("\n自动过滤统计:"));
    println!(
        "{}",
        tr!(
            "  排除目录: {} 个 | ignore 目录: {} 个 | ignore 文件: {} 个",
            report.skipped_excluded_dirs,
            report.skipped_ignored_dirs,
            report.skipped_ignored_files
        )
    );
    println!(
        "{}",
        tr!(
            "  排除扩展名: {} 个 | 凭据防火墙: {} 个 | 云盘占位: {} 个 | 超限: {} 个 | 关 OCR 跳过图片: {} 张 | 其它非索引类型: {} 个",
            report.skipped_excluded_ext,
            report.skipped_secret,
            report.skipped_cloud,
            report.skipped_oversize,
            report.skipped_ocr_disabled,
            report.skipped_unsupported
        )
    );

    if !report.top_dirs_by_files.is_empty() {
        println!(
            "{}",
            tr!("\n文件最多子目录 (Top {}):", report.top_dirs_by_files.len())
        );
        for d in &report.top_dirs_by_files {
            println!(
                "{}",
                tr!(
                    "  {:>6} 文件 ({:>8}, {:>4} 图)  {}",
                    d.files,
                    human_bytes(d.bytes),
                    d.images,
                    display_path(&d.path.to_string_lossy())
                )
            );
        }
    }
    if !report.top_dirs_by_images.is_empty() {
        println!(
            "{}",
            tr!(
                "\n图片最多子目录 (Top {}):",
                report.top_dirs_by_images.len()
            )
        );
        for d in &report.top_dirs_by_images {
            println!(
                "{}",
                tr!(
                    "  {:>6} 图  ({:>6} 文件)  {}",
                    d.images,
                    d.files,
                    display_path(&d.path.to_string_lossy())
                )
            );
        }
    }
    if !report.top_largest_files.is_empty() {
        println!(
            "{}",
            tr!("\n最大可收录文件 (Top {}):", report.top_largest_files.len())
        );
        for f in &report.top_largest_files {
            println!(
                "  {:>8}  [{}]  {}",
                human_bytes(f.bytes),
                f.mode,
                display_path(&f.path.to_string_lossy())
            );
        }
    }
    if !report.ext_breakdown.is_empty() {
        let summary: Vec<String> = report
            .ext_breakdown
            .iter()
            .map(|e| format!("{}({})", e.ext, e.files))
            .collect();
        println!("{}", tr!("\n主要扩展名分布: {}", summary.join(", ")));
    }
    println!(
        "{}",
        tr!(
            "\n确认无误后可执行: dowse add \"{}\" --gitignore {} --ocr {}",
            display_path(&report.target_dir.to_string_lossy()),
            report.effective_respect_gitignore,
            report.effective_ocr_enabled
        )
    );
    Ok(())
}

fn root_moved_message(m: &dowse::RootMove) -> String {
    tr!(
        "盘符已变化: {} → {}",
        display_path(&m.from.to_string_lossy()),
        display_path(&m.to.to_string_lossy())
    )
}

/// 对账一个根目录，带进度显示。
fn reconcile_root(root: &Path, updater: &mut IndexUpdater) -> Result<dowse::ReconcileStats> {
    let progress = Progress::start(tr_str("检查索引"));
    reconcile_with_progress(root, updater, |p| progress.on_index(p))
}

/// `dowse roots`：查看或设置各已注册根目录的 `.gitignore` / OCR 开关。
fn roots_cmd(action: RootsAction) -> Result<()> {
    let dir = index_dir()?;
    match action {
        RootsAction::List => {
            let status = index_status(&dir)
                .context(tr_str("读不到索引状态，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))?;
            if status.roots.is_empty() {
                println!("{}", tr_str("已注册根目录: (无)"));
                return Ok(());
            }
            for r in &status.roots {
                let opts = status.root_options.get(r).copied().unwrap_or_default();
                println!(
                    "{}  [.gitignore={}, OCR={}, {}={}]",
                    display_path(&r.to_string_lossy()),
                    flag_cn(opts.effective_respect_gitignore(&status.rules)),
                    flag_cn(opts.effective_ocr_enabled()),
                    tr_str("媒体文字"),
                    flag_cn(opts.effective_media_text_enabled())
                );
            }
        }
        RootsAction::Set {
            dir: target,
            gitignore,
            ocr,
            media_text,
            reconcile: run_reconcile,
        } => {
            let changed = gitignore.is_some() || ocr.is_some() || media_text.is_some();
            if !changed && !run_reconcile {
                anyhow::bail!(tr_str(
                    "请至少传入 --gitignore <true|false>、--ocr <true|false>、--media-text <true|false> 或 --reconcile"
                ));
            }
            let roots = registered_roots(&dir)
                .context(tr_str("读不到已注册的索引根，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))?;
            let matched = roots
                .into_iter()
                .find(|r| dowse::same_root_path(r, &target))
                .with_context(|| tr!("目录 {} 不是已注册的索引根", target.display()))?;

            if changed {
                let mut opts = root_options_for(&dir, &matched)?;
                if let Some(g) = gitignore {
                    opts.respect_gitignore = Some(g);
                }
                if let Some(o) = ocr {
                    opts.ocr_enabled = Some(o);
                }
                if let Some(m) = media_text {
                    opts.media_text_enabled = Some(m);
                }
                set_root_options(&dir, &matched, opts).map_err(annotate_if_writer_lock_busy)?;
            }

            let rules = load_rules(&dir);
            let updated = root_options_for(&dir, &matched)?;
            println!(
                "{}",
                tr!(
                    "已更新根目录策略: {}  [.gitignore={}, OCR={}, 媒体文字={}]",
                    display_path(&matched.to_string_lossy()),
                    flag_cn(updated.effective_respect_gitignore(&rules)),
                    flag_cn(updated.effective_ocr_enabled()),
                    flag_cn(updated.effective_media_text_enabled())
                )
            );
            if run_reconcile {
                let mut updater = open_cli_updater(&dir)?;
                let stats = reconcile_root(&matched, &mut updater)?;
                println!(
                    "{}",
                    tr!(
                        "对账完成: 新增 {} / 更新 {} / 清理 {}",
                        stats.added,
                        stats.modified,
                        stats.removed
                    )
                );
            } else if changed {
                println!(
                    "{}",
                    tr!(
                        "提示: 存量文件会在下次启动桌面端或 `dowse watch` 时自动同步；想立刻同步可加 `--reconcile` 或重跑 `dowse add \"{}\"`。",
                        display_path(&matched.to_string_lossy())
                    )
                );
            }
        }
        RootsAction::Remove { dir: target } => {
            let roots = registered_roots(&dir)
                .context(tr_str("读不到已注册的索引根，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))?;
            let matched = roots
                .into_iter()
                .find(|r| dowse::same_root_path(r, &target))
                .with_context(|| tr!("目录 {} 不是已注册的索引根", target.display()))?;
            let mut updater = open_cli_updater(&dir)?;
            let progress = Progress::start(tr_str("移除目录"));
            let stats = remove_root(&dir, &matched, &mut updater)?;
            drop(progress);
            println!(
                "{}",
                tr!(
                    "已移除根目录: {}（清理文档 {} 篇）",
                    display_path(&matched.to_string_lossy()),
                    stats.removed
                )
            );
        }
        RootsAction::Rebuild => {
            let progress = Progress::start(tr_str("扫描文件"));
            let result = rebuild_all_roots_with_progress(&dir, None, |p| progress.on_index(p))
                .map_err(annotate_if_writer_lock_busy)?;
            drop(progress);
            for root in &result.offline_roots {
                eprintln!(
                    "{}",
                    tr!(
                        "警告: 目录当前离线，已保留注册但未收录: {}（恢复后运行 `dowse roots reconcile`）",
                        display_path(&root.to_string_lossy())
                    )
                );
            }
            println!(
                "{}",
                tr!(
                    "重建完成: {} 个根目录, 收录 {} 个文件, 跳过 {} 个（其中 {} 个因体积超限）, 用时 {:.1}s",
                    result.rebuilt_roots.len(),
                    result.stats.indexed,
                    result.stats.skipped,
                    result.stats.skipped_oversize,
                    result.stats.seconds
                )
            );
            let any_ocr = result
                .rebuilt_roots
                .iter()
                .any(|root| root_options_for(&dir, root).is_ok_and(|o| o.effective_ocr_enabled()));
            if any_ocr {
                run_ocr(&dir)?;
            }
        }
        RootsAction::Reconcile { dir: target } => {
            let mut roots = registered_roots(&dir)
                .context(tr_str("读不到已注册的索引根，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))?;
            let mut updater = open_cli_updater(&dir)?;
            let moves = follow_moved_drives(&mut updater)?;
            for m in &moves {
                println!("{}", root_moved_message(m));
            }
            if !moves.is_empty() {
                roots = registered_roots(&dir)?;
            }
            if let Some(target) = target {
                // 用旧盘符指定目录也认。
                let target = moves
                    .iter()
                    .find(|m| dowse::same_root_path(&m.from, &target))
                    .map_or(target, |m| m.to.clone());
                let matched = roots
                    .into_iter()
                    .find(|r| dowse::same_root_path(r, &target))
                    .with_context(|| tr!("目录 {} 不是已注册的索引根", target.display()))?;
                let stats = reconcile_root(&matched, &mut updater)?;
                println!(
                    "{}",
                    tr!(
                        "对账完成: {}  [新增 {} / 更新 {} / 清理 {}]",
                        display_path(&matched.to_string_lossy()),
                        stats.added,
                        stats.modified,
                        stats.removed
                    )
                );
            } else {
                let progress = Progress::start(tr_str("检查索引"));
                let orphans = reconcile_orphans(&roots, &mut updater);
                drop(progress);
                if let Err(err) = orphans {
                    eprintln!("{}", tr!("警告: 孤儿文档清理失败: {err:#}"));
                }
                let mut total_added = 0usize;
                let mut total_modified = 0usize;
                let mut total_removed = 0usize;
                let mut skipped_missing = 0usize;
                for root in &roots {
                    let shown = display_path(&root.to_string_lossy());
                    let skipped = match path_availability(&dir, root) {
                        PathAvailability::Available => None,
                        PathAvailability::DriveNotConnected => {
                            Some(tr!("警告: 跳过 {shown}，所在磁盘未连接（索引保持不变）"))
                        }
                        PathAvailability::DifferentDrive => Some(tr!(
                            "警告: 跳过 {shown}，这个盘符现在是另一个磁盘（索引保持不变）"
                        )),
                        PathAvailability::Missing => Some(tr!(
                            "警告: 跳过不存在的根目录 {shown}（可用 `dowse roots remove` 移除）"
                        )),
                    };
                    if let Some(warning) = skipped {
                        skipped_missing += 1;
                        eprintln!("{warning}");
                        continue;
                    }
                    match reconcile_root(root, &mut updater) {
                        Ok(stats) => {
                            total_added += stats.added;
                            total_modified += stats.modified;
                            total_removed += stats.removed;
                            if stats.added > 0 || stats.modified > 0 || stats.removed > 0 {
                                println!(
                                    "{}",
                                    tr!(
                                        "  {}  [新增 {} / 更新 {} / 清理 {}]",
                                        display_path(&root.to_string_lossy()),
                                        stats.added,
                                        stats.modified,
                                        stats.removed
                                    )
                                );
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "{}",
                                tr!(
                                    "警告: 对账 {} 失败: {err:#}",
                                    display_path(&root.to_string_lossy())
                                )
                            );
                        }
                    }
                }
                println!(
                    "{}",
                    tr!(
                        "全量对账完成 ({} 个根目录，跳过缺失 {} 个): 合计 新增 {} / 更新 {} / 清理 {}",
                        roots.len(),
                        skipped_missing,
                        total_added,
                        total_modified,
                        total_removed
                    )
                );
            }
        }
    }
    Ok(())
}

/// `dowse rules show`/`set`/`preset`/`export`/`import`。
fn rules_cmd(action: RulesAction) -> Result<()> {
    let dir = index_dir()?;
    match action {
        RulesAction::Show => {
            let rules = load_rules(&dir);
            println!("{}", tr_str("当前索引规则:"));
            print_rules(&rules);
        }
        RulesAction::Set {
            exclude,
            exclude_ext,
            ignore_pattern,
            add_ext,
            max_file_mb,
            max_text_file_mb,
            head_only_text_kb,
            save_every_min,
            read_threads,
            skip_cloud,
            respect_gitignore,
        } => {
            // 在现有规则的基础上改：只覆盖显式给出的项，未给出的保持原值。
            let mut rules = load_rules(&dir);
            if let Some(exclude) = exclude {
                rules.exclude_dirs = exclude;
            }
            if let Some(exclude_ext) = exclude_ext {
                rules.exclude_exts = exclude_ext;
            }
            if let Some(ignore_pattern) = ignore_pattern {
                rules.ignore_patterns = ignore_pattern;
            }
            if let Some(add_ext) = add_ext {
                rules.extra_text_exts = add_ext;
            }
            if let Some(max_file_mb) = max_file_mb {
                rules.max_file_mb = max_file_mb;
            }
            if let Some(max_text_file_mb) = max_text_file_mb {
                rules.max_text_file_mb = if max_text_file_mb == 0 {
                    None
                } else {
                    Some(max_text_file_mb)
                };
            }
            if let Some(head_only_text_kb) = head_only_text_kb {
                rules.head_only_text_kb = head_only_text_kb;
            }
            if let Some(save_every_min) = save_every_min {
                rules.save_every_min = save_every_min;
            }
            if let Some(read_threads) = read_threads {
                rules.read_threads = read_threads;
            }
            if let Some(skip_cloud) = skip_cloud {
                rules.skip_cloud_placeholders = skip_cloud;
            }
            if let Some(respect_gitignore) = respect_gitignore {
                rules.respect_gitignore = respect_gitignore;
            }
            // save_rules 内部会 normalize；这里也 normalize 一份用于即时回显，
            // 让打印出来的就是最终落盘的样子（去空白/去点/小写/去重）。
            rules.normalize();
            save_rules(&dir, &rules)?;
            println!("{}", tr_str("规则已更新:"));
            print_rules(&rules);
            println!(
                "{}",
                tr_str(
                    "\n提示: 规则修改后需要重建索引（dowse index <目录>）才能完全生效——已在索引里的文件不会被自动重新评估。"
                )
            );
        }
        RulesAction::Preset { action } => match action {
            PresetAction::List => {
                println!("{}", tr_str("内置规则预设:"));
                for p in builtin_presets() {
                    println!("  {:<16} {}", p.name, p.description);
                }
                println!("{}", tr_str("\n查看详情: dowse rules preset show <名称>"));
                println!(
                    "{}",
                    tr_str("套用预设: dowse rules preset apply <名称> [--merge]")
                );
            }
            PresetAction::Show { name } => {
                let preset = find_builtin_preset(&name).with_context(|| {
                    tr!("未找到内置预设 \"{name}\"，运行 `dowse rules preset list` 查看可用名称")
                })?;
                println!("{}", serde_json::to_string_pretty(&preset)?);
            }
            PresetAction::Apply { name, merge } => {
                let preset = find_builtin_preset(&name).with_context(|| {
                    tr!("未找到内置预设 \"{name}\"，运行 `dowse rules preset list` 查看可用名称")
                })?;
                apply_loaded_preset(&dir, &preset, merge)?;
            }
        },
        RulesAction::Export {
            file,
            name,
            description,
        } => {
            let rules = load_rules(&dir);
            let default_name = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("custom-dowse-rules")
                .to_string();
            let preset = RulePreset {
                name: name.unwrap_or(default_name),
                description: description
                    .unwrap_or_else(|| tr_str("从本地 Dowse 索引规则导出的可分享预设").to_string()),
                rules,
                default_root_options: None,
            };
            export_preset_to_file(&file, &preset)?;
            println!("{}", tr!("已导出预设到: {}", file.display()));
        }
        RulesAction::Import { file, merge } => {
            let preset = load_preset_from_file(&file)?;
            apply_loaded_preset(&dir, &preset, merge)?;
        }
    }
    Ok(())
}

fn apply_loaded_preset(index_dir: &Path, preset: &RulePreset, merge: bool) -> Result<()> {
    let final_rules = if merge {
        let current = load_rules(index_dir);
        merge_rules(&current, &preset.rules)
    } else {
        let mut r = preset.rules.clone();
        let current = load_rules(index_dir);
        r.save_every_min = current.save_every_min;
        r.read_threads = current.read_threads;
        r.normalize();
        r
    };
    save_rules(index_dir, &final_rules)?;
    println!(
        "{}",
        tr!(
            "已{}预设 [{}]: {}",
            if merge {
                tr_str("合并")
            } else {
                tr_str("套用")
            },
            preset.name,
            preset.description
        )
    );
    print_rules(&final_rules);
    if let Some(root_opts) = preset.default_root_options {
        println!(
            "{}",
            tr!(
                "\n建议新增目录时搭配根策略: --gitignore {} --ocr {}",
                root_opts.effective_respect_gitignore(&final_rules),
                root_opts.effective_ocr_enabled()
            )
        );
    }
    Ok(())
}

/// 把一份索引规则按统一缩进格式打给用户，`status` 和 `rules` 两处共用。
fn print_rules(rules: &IndexRules) {
    let fmt_list = |items: &[String]| {
        if items.is_empty() {
            tr_str("(无)").to_string()
        } else {
            items.join(", ")
        }
    };
    println!("{}", tr!("  排除目录: {}", fmt_list(&rules.exclude_dirs)));
    println!("{}", tr!("  排除扩展名: {}", fmt_list(&rules.exclude_exts)));
    println!(
        "{}",
        tr!("  全局忽略模式: {}", fmt_list(&rules.ignore_patterns))
    );
    println!(
        "{}",
        tr!("  追加文本扩展名: {}", fmt_list(&rules.extra_text_exts))
    );
    println!("{}", tr!("  单文件体积上限: {} MB", rules.max_file_mb));
    match rules.max_text_file_mb {
        Some(mb) => println!("{}", tr!("  纯文本体积上限: {mb} MB")),
        None => println!(
            "{}",
            tr!(
                "  纯文本体积上限: 跟随单文件上限 ({} MB)",
                rules.max_file_mb
            )
        ),
    }
    if rules.head_only_text_kb == 0 {
        println!("{}", tr_str("  超限纯文本处理: 直接跳过"));
    } else {
        println!(
            "{}",
            tr!("  超限纯文本处理: 仅索引前 {} KB", rules.head_only_text_kb)
        );
    }
    if rules.save_every_min == 0 {
        println!("{}", tr_str("  同步时保存进度: 仅在最后"));
    } else {
        println!(
            "{}",
            tr!("  同步时保存进度: 每 {} 分钟", rules.save_every_min)
        );
    }
    if rules.read_threads == 0 {
        println!("{}", tr_str("  同时读取文件数: 自动"));
    } else {
        println!("{}", tr!("  同时读取文件数: {}", rules.read_threads));
    }
    println!(
        "{}",
        tr!(
            "  跳过云盘未下载文件: {}",
            if rules.skip_cloud_placeholders {
                tr_str("开启")
            } else {
                tr_str("关闭")
            }
        )
    );
    println!(
        "{}",
        tr!(
            "  尊重 .gitignore / .dowseignore: {}",
            if rules.respect_gitignore {
                tr_str("开启")
            } else {
                tr_str("仅 .dowseignore")
            }
        )
    );
}

/// 把字节数格式化成人类可读的 B/KB/MB/GB（1024 进制）。
fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    const UNITS_FR: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let units = if lang() == Lang::Fr { UNITS_FR } else { UNITS };
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} {}", units[0])
    } else {
        format!("{v:.1} {}", units[i])
    }
}

/// 把时长格式化成"X 秒/分钟/小时/天前"。
fn human_ago(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        tr!("{s} 秒前")
    } else if s < 3600 {
        tr!("{} 分钟前", s / 60)
    } else if s < 86400 {
        tr!("{} 小时前", s / 3600)
    } else {
        tr!("{} 天前", s / 86400)
    }
}

/// `dowse watch`：挂上文件监听，把事件和提交批次实时打到终端，Ctrl+C 退出。
/// 纯调试用途——托盘常驻程序才是监听的正式宿主。
fn watch(dir: Option<PathBuf>) -> Result<()> {
    let index = index_dir()?;
    let effective_override = has_effective_index_dir_override(&index);

    // 监听哪些根：显式给了目录就用它（未隔离全局索引时必须已是注册根），否则用索引里注册的根。
    let roots: Vec<PathBuf> = match dir {
        Some(d) => {
            let canon = d.canonicalize().context(tr_str("目标目录不存在"))?;
            validate_global_watch_target(effective_override, &index, &canon)?;
            vec![canon]
        }
        None => {
            let roots = registered_roots(&index)
                .context(tr_str("读不到已注册的索引根，先跑 `dowse index <目录>` 建一次索引；若是升级后索引版本不符，请跑 `dowse roots rebuild`"))?;
            if roots.is_empty() {
                anyhow::bail!(tr_str(
                    "索引里没有已注册的根目录，先跑 `dowse index <目录>`"
                ));
            }
            roots
        }
    };

    println!("{}", tr_str("监听目录："));
    for r in &roots {
        println!("  {}", r.display());
    }
    println!("{}", tr_str("按 Ctrl+C 退出。\n"));

    let updater = Arc::new(Mutex::new(open_cli_updater(&index)?));
    let stop = Arc::new(AtomicBool::new(false));

    // Ctrl+C：置停止位，run_watch 下个窗口 tick（≤500ms）看到后干净退出。
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || {
            eprintln!("{}", tr_str("\n收到 Ctrl+C，正在停止监听…"));
            stop.store(true, Ordering::Relaxed);
        })
        .context(tr_str("安装 Ctrl+C 处理器失败"))?;
    }

    // OCR 是独立的后台低优先级管线，跟文本监听并行跑，互不阻塞；没有可用语言包
    // 时 start() 返回 None，打印一行提示，watch 主流程照常继续（不因此报错退出）。
    let ocr_pipeline =
        OcrPipeline::start(updater.clone(), index.clone(), DEFAULT_WORKERS, |pending| {
            println!("{}", tr!("OCR 队列剩余 {pending} 张待识别"));
        });

    watch_roots_auto(&index, &roots, updater, stop, |progress| match progress {
        WatchProgress::Received(ev) => println!("{}", tr!("  事件  {ev:?}")),
        WatchProgress::Committed {
            batch_size,
            outcome,
        } => println!(
            "{}",
            tr!(
                "提交一批：{batch_size} 项 → 收录 {} / 删除 {} / 跳过 {}",
                outcome.upserted,
                outcome.removed,
                outcome.skipped
            )
        ),
        WatchProgress::RootMoved(m) => println!("{}", root_moved_message(&m)),
        // 开始和结束已经写进诊断日志。
        WatchProgress::Syncing { .. } | WatchProgress::SyncEnded { .. } => {}
        WatchProgress::CommitFailed(err) => {
            eprintln!("{}", tr!("提交失败（已退回队列，下个窗口重试）：{err}"))
        }
    })?;

    if let Some(pipeline) = ocr_pipeline {
        pipeline.stop();
    }

    println!("{}", tr_str("监听已停止。"));
    Ok(())
}

/// 把扩展名过滤参数清洗成一串可用的扩展名：剔除空串——`md,,txt` 会拆出 `""`，
/// 留着它会去匹配"没有扩展名"的文件，把结果悄悄放宽；再做 trim + 小写归一——
/// 索引里的 ext 字段是小写无空格的（见 extract.rs 的 `to_ascii_lowercase`），
/// `"md, PDF"` 这种带空格/大写的输入不归一就会静默匹配不到任何文件。CLI（clap
/// 按逗号拆好的 `Vec<String>`）和 MCP（单个逗号分隔字符串自己 `split(',')`）两条
/// 入口共用这套清洗规则，保证同样的输入在两处得到同样的解释，不用各写一份解析器。
/// 空列表表示不按扩展名过滤。
pub(crate) fn clean_ext_tokens<'a, I>(tokens: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    tokens
        .into_iter()
        .map(|s| s.trim().trim_start_matches('.'))
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// 把命中区间用 `open`/`close` 包起来切片重组（终端染色和 MCP 的 «» 标记
/// 共用）。区间是字节偏移，依赖 `SearchHit.highlighted` 的契约：已按起点排序、
/// 互不重叠、落在 UTF-8 边界上（由 dowse::normalize_ranges 保证），
/// 所以这里游标只前进不回退。
pub(crate) fn wrap_highlight_ranges(
    fragment: &str,
    ranges: &[std::ops::Range<usize>],
    open: &str,
    close: &str,
) -> String {
    let mut out = String::with_capacity(fragment.len() + ranges.len() * (open.len() + close.len()));
    let mut cursor = 0;
    for r in ranges {
        out.push_str(&fragment[cursor..r.start]);
        out.push_str(open);
        out.push_str(&fragment[r.start..r.end]);
        out.push_str(close);
        cursor = r.end;
    }
    out.push_str(&fragment[cursor..]);
    out
}

/// 终端里把命中区间染成黄色，并把换行压成空格（结果行是单行展示）。
fn render_snippet(fragment: &str, ranges: &[std::ops::Range<usize>]) -> String {
    wrap_highlight_ranges(fragment, ranges, "\x1b[33;1m", "\x1b[0m").replace('\n', " ")
}

#[cfg(test)]
pub(crate) fn enable_fast_test_walkdir() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // 避免管理员环境下单元测试对单文件临时目录反复触发全卷 C:\ $MFT 扫描。
        unsafe {
            std::env::set_var("DOWSE_FORCE_SLOW_LANE", "1");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_overwrite_guard_allows_when_env_override_or_force() {
        let temp_dir = PathBuf::from(r"C:\Users\demo\AppData\Local\Temp");
        let target_in_temp = temp_dir.join("sandbox-test");
        let multi_roots = vec![PathBuf::from(r"C:\repo-a"), PathBuf::from(r"C:\repo-b")];

        // DOWSE_INDEX_DIR set -> allowed even for temp target and multi-root overwrite.
        assert!(
            validate_global_index_overwrite(true, false, &target_in_temp, &multi_roots, &temp_dir)
                .is_ok()
        );
        // --force set -> allowed even without env override.
        assert!(
            validate_global_index_overwrite(false, true, &target_in_temp, &multi_roots, &temp_dir)
                .is_ok()
        );
    }

    #[test]
    fn global_overwrite_guard_allows_zero_or_same_single_root_and_rejects_different_single_root() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let normal_dir = PathBuf::from(r"C:\Users\demo\Documents");
        assert!(
            validate_global_index_overwrite(false, false, &normal_dir, &[], temp_dir.path())
                .is_ok()
        );
        // 相同单根重建（大小写/斜杠不同也视作同一根）放行
        assert!(
            validate_global_index_overwrite(
                false,
                false,
                &normal_dir,
                &[PathBuf::from(r"c:/users/demo/documents")],
                temp_dir.path()
            )
            .is_ok()
        );
        // 单根异目录无 --force 必须拦截，显式传 --force 放行
        let other_root = [PathBuf::from(r"C:\Users\demo\Notes")];
        let err = validate_global_index_overwrite(
            false,
            false,
            &normal_dir,
            &other_root,
            temp_dir.path(),
        )
        .expect_err("expected single-root different directory overwrite to be rejected");
        let msg = err.to_string();
        assert!(msg.contains("dowse add"), "unexpected message: {msg}");
        assert!(msg.contains("--force"), "unexpected message: {msg}");
        assert!(
            validate_global_index_overwrite(false, true, &normal_dir, &other_root, temp_dir.path())
                .is_ok()
        );
    }

    #[test]
    fn global_overwrite_guard_rejects_multi_root_wipe_without_force() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let normal_dir = PathBuf::from(r"C:\Users\demo\Documents");
        let multi_roots = vec![
            PathBuf::from(r"C:\Users\demo\RepoA"),
            PathBuf::from(r"C:\Users\demo\RepoB"),
        ];
        let err = validate_global_index_overwrite(
            false,
            false,
            &normal_dir,
            &multi_roots,
            temp_dir.path(),
        )
        .expect_err("expected multi-root global overwrite to be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("拒绝覆盖全局多根目录索引"),
            "unexpected message: {msg}"
        );
        assert!(msg.contains("dowse add"), "unexpected message: {msg}");
        assert!(msg.contains("DOWSE_INDEX_DIR"), "unexpected message: {msg}");
        assert!(msg.contains("--force"), "unexpected message: {msg}");
    }

    #[test]
    fn global_overwrite_guard_rejects_temp_target_even_with_zero_or_one_root() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let nested_temp = temp_dir
            .path()
            .join("life-archive-test-123")
            .join("sources");
        std::fs::create_dir_all(&nested_temp).expect("mkdir");

        for existing in [vec![], vec![PathBuf::from(r"C:\Users\demo\Knowledge")]] {
            let err = validate_global_index_overwrite(
                false,
                false,
                &nested_temp,
                &existing,
                temp_dir.path(),
            )
            .expect_err("expected temp target into global index to be rejected");
            let msg = err.to_string();
            assert!(
                msg.contains("拒绝将临时目录写入全局 Dowse 索引"),
                "unexpected message: {msg}"
            );
            assert!(msg.contains("DOWSE_INDEX_DIR"), "unexpected message: {msg}");
            assert!(msg.contains("--force"), "unexpected message: {msg}");
        }

        // dowse add 对未隔离全局索引同样拦截临时目录
        let add_err = validate_global_add_root(false, &nested_temp, temp_dir.path())
            .expect_err("dowse add into global index must reject temp target");
        assert!(
            add_err
                .to_string()
                .contains("拒绝将临时目录写入全局 Dowse 索引")
        );
        assert!(validate_global_add_root(true, &nested_temp, temp_dir.path()).is_ok());
    }

    #[test]
    fn env_override_helpers_reject_blank_and_self_pointing_global_index() {
        assert_eq!(parse_non_empty_index_dir_env(None), None);
        assert_eq!(parse_non_empty_index_dir_env(Some("")), None);
        assert_eq!(parse_non_empty_index_dir_env(Some("   \t  ")), None);
        assert_eq!(
            parse_non_empty_index_dir_env(Some(r"  D:\tmp\dowse-idx  ")),
            Some(PathBuf::from(r"D:\tmp\dowse-idx"))
        );

        let global_idx = PathBuf::from(r"C:\Users\demo\AppData\Local\dowse\data\index");
        let isolated_idx = PathBuf::from(r"D:\sandbox\isolated-index");
        assert!(!is_effective_index_dir_override(
            false,
            &isolated_idx,
            Some(&global_idx)
        ));
        assert!(!is_effective_index_dir_override(
            true,
            Path::new(r"c:/users/demo/appdata/local/dowse/data/index"),
            Some(&global_idx)
        ));
        assert!(is_effective_index_dir_override(
            true,
            &isolated_idx,
            Some(&global_idx)
        ));
    }

    #[test]
    fn guard_global_index_command_aborts_on_corrupt_or_needs_rebuild_meta_and_watch_checks_roots() {
        let storage = tempfile::tempdir().expect("storage");
        let idx_dir = storage.path().join("index");
        let meta_path = storage.path().join("index-meta.json");
        let non_temp = PathBuf::from(r"C:\Users\demo\NewTarget");
        let fake_temp = storage.path().join("custom-temp");
        std::fs::create_dir_all(&fake_temp).unwrap();

        // 1) meta.json 损坏时绝不能退化为空 roots 放行覆盖，必须报错中止
        std::fs::write(&meta_path, b"{corrupt-json").unwrap();
        assert!(
            guard_global_index_command(false, false, &idx_dir, &non_temp, &fake_temp).is_err(),
            "corrupt meta.json must abort unforced global rebuild"
        );
        // 显式 --force 允许修复重建
        assert!(guard_global_index_command(false, true, &idx_dir, &non_temp, &fake_temp).is_ok());

        // 2) NeedsRebuild 状态（旧 schema_version=1，registered_roots 会报错）仍可恢复历史 roots 并拦截覆盖
        let legacy_meta = serde_json::json!({
            "schema_version": 1,
            "roots": [r"C:\Users\demo\RepoA", r"C:\Users\demo\RepoB"]
        });
        std::fs::write(&meta_path, serde_json::to_vec(&legacy_meta).unwrap()).unwrap();
        let err = guard_global_index_command(false, false, &idx_dir, &non_temp, &fake_temp)
            .expect_err("NeedsRebuild multi-root meta must still block unforced wipe");
        assert!(err.to_string().contains("拒绝覆盖全局多根目录索引"));

        // 3) dowse watch <dir> 未隔离全局索引时拒绝未注册目录，已注册目录或有效隔离放行
        let watch_err = validate_global_watch_target(false, &idx_dir, &non_temp)
            .expect_err("unregistered watch target without DOWSE_INDEX_DIR must be rejected");
        assert!(watch_err.to_string().contains("dowse add"));
        assert!(watch_err.to_string().contains("DOWSE_INDEX_DIR"));
        assert!(
            validate_global_watch_target(false, &idx_dir, Path::new(r"C:\Users\demo\RepoA"))
                .is_ok()
        );
        assert!(validate_global_watch_target(true, &idx_dir, &non_temp).is_ok());
    }

    #[test]
    fn writer_lock_conflict_reports_accurate_mutex_hint_and_cli_search_rejects_zero_limit() {
        enable_fast_test_walkdir();
        let err = validate_cli_search_limit(0).expect_err("limit=0 must fail");
        assert_eq!(err.to_string(), "limit (-n) 必须大于 0");
        assert!(validate_cli_search_limit(1).is_ok());

        let idx_tmp = tempfile::tempdir().unwrap();
        let docs_tmp = tempfile::Builder::new()
            .prefix("dowse-cli-lock-")
            .tempdir()
            .unwrap();
        std::fs::write(docs_tmp.path().join("a.md"), "hello").unwrap();
        dowse::rebuild_index(idx_tmp.path(), docs_tmp.path()).unwrap();

        let _held_updater = IndexUpdater::open(idx_tmp.path()).unwrap();
        let lock_err = match open_cli_updater(idx_tmp.path()) {
            Ok(_) => panic!("second IndexUpdater must fail with writer lock conflict"),
            Err(err) => err,
        };
        let rendered = format!("{lock_err:#}");
        assert!(
            rendered.contains("索引写入锁正被后台常驻 dowse-app 或 dowse watch 占用"),
            "expected accurate writer lock hint, got: {rendered}"
        );
        assert!(
            !rendered.contains("dowse index"),
            "writer lock busy error must never mislead user to run `dowse index`: {rendered}"
        );
    }
}
