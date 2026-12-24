//! 建索引前干跑体检（[`inspect_dir`]）：只扫目录元数据，不读文件内容、不跑 OCR、
//! 不碰索引写入端，秒级预估即将收录的文件/图片规模、大户子目录与超大文件，消除
//! "往主工作区加根怕把索引搞爆"的黑盒恐惧。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::ignore_rules::IgnoreMatcher;
use crate::ocr::{MAX_IMAGE_BYTES, is_image};
use crate::ocr_worker::DEFAULT_WORKERS;
use crate::rules::IndexRules;

/// 干跑体检的可选参数（对应根目录将要使用的策略覆盖）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InspectOptions {
    /// 是否尊重 `.gitignore`；`None` 表示跟随 `IndexRules::respect_gitignore`。
    pub respect_gitignore: Option<bool>,
    /// 是否启用图片与扫描件 PDF 离线 OCR；`None` 表示启用。
    pub ocr_enabled: Option<bool>,
    /// Top N 大户目录 / 最大文件 / 扩展名分布的返回条数，默认 `5`。
    pub top_n: usize,
}

impl Default for InspectOptions {
    fn default() -> Self {
        Self {
            respect_gitignore: None,
            ocr_enabled: None,
            top_n: 5,
        }
    }
}

/// 一级子目录（或根目录直属文件桶）的收录规模统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirBucketStat {
    /// 子目录路径（根目录直属文件归入 `<root>` 本身）。
    pub path: PathBuf,
    /// 预计会被索引的文件数（文本 + 文档 + 启用时的图片）。
    pub files: usize,
    /// 这些文件在磁盘上的原始总字节数。
    pub bytes: u64,
    /// 其中的待 OCR 图片数量。
    pub images: usize,
}

/// 单个预计收录大文件的摘要信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSizeStat {
    /// 文件完整路径。
    pub path: PathBuf,
    /// 小写扩展名（无扩展名为空串）。
    pub ext: String,
    /// 文件磁盘字节数。
    pub bytes: u64,
    /// 预计索引模式：`"full"`（全文）、`"head-only"`（仅头部样本）、`"doc"`（PDF/Office/ipynb）、`"image"`（OCR）。
    pub mode: String,
}

/// 按扩展名聚合的预计收录统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtBreakdownStat {
    /// 小写扩展名（无扩展名记为 `"(none)"`）。
    pub ext: String,
    /// 预计收录文件数。
    pub files: usize,
    /// 原始磁盘总字节数。
    pub bytes: u64,
}

/// 干跑体检完整报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InspectReport {
    /// 规范化后的目标根目录。
    pub target_dir: PathBuf,
    /// 本次预演生效的 `.gitignore` 开关。
    pub effective_respect_gitignore: bool,
    /// 本次预演生效的离线 OCR 开关。
    pub effective_ocr_enabled: bool,
    /// 超限纯文本仅索引头部样本的 KB 预算（`0` 表示直接跳过）。
    pub head_only_text_kb: u64,
    /// 全文索引的纯文本/代码文件数。
    pub text_files: usize,
    /// 全文索引的纯文本/代码原始字节数。
    pub text_bytes: u64,
    /// 超过纯文本上限、转为"仅索引头部样本"的纯文本/数据文件数。
    pub head_only_text_files: usize,
    /// 上述头部样本文件的原始磁盘总字节数。
    pub head_only_text_bytes: u64,
    /// 预计收录的文档类文件数（PDF / Office / ipynb）。
    pub doc_files: usize,
    /// 预计收录的文档类原始字节数。
    pub doc_bytes: u64,
    /// 预计入列 OCR 的图片数（`effective_ocr_enabled == false` 时为 `0`）。
    pub image_files: usize,
    /// 预计入列 OCR 的图片原始字节数。
    pub image_bytes: u64,
    /// 命中 `exclude_dirs` 或 `.` 前缀跳过的目录数。
    pub skipped_excluded_dirs: usize,
    /// 命中 `ignore_patterns` / `.gitignore` / `.dowseignore` 跳过的目录数。
    pub skipped_ignored_dirs: usize,
    /// 命中 `ignore_patterns` / `.gitignore` / `.dowseignore` 跳过的文件数。
    pub skipped_ignored_files: usize,
    /// 命中 `exclude_exts` 跳过的文件数。
    pub skipped_excluded_ext: usize,
    /// 命中硬编码敏感凭据防火墙（`.env`、`.ssh`、私钥等）拦截的文件数。
    pub skipped_secret: usize,
    /// 跳过未下载到本地的云盘占位目录/文件数。
    pub skipped_cloud: usize,
    /// 因体积超限被跳过的文件数（未被 `head_only_text_kb` 接管的超限文件）。
    pub skipped_oversize: usize,
    /// 因当前配置关闭 OCR 而跳过的图片数。
    pub skipped_ocr_disabled: usize,
    /// 其它不在索引白名单内的二进制/媒体文件数。
    pub skipped_unsupported: usize,
    /// 预计收录文件数最多的 Top N 一级子目录。
    pub top_dirs_by_files: Vec<DirBucketStat>,
    /// 待 OCR 图片最多的 Top N 一级子目录。
    pub top_dirs_by_images: Vec<DirBucketStat>,
    /// 预计收录的体积最大 Top N 文件。
    pub top_largest_files: Vec<FileSizeStat>,
    /// 预计收录文件的扩展名分布（按文件数降序，至多 10 项）。
    pub ext_breakdown: Vec<ExtBreakdownStat>,
    /// 目标目录所在卷类型：`"fixed"` / `"removable"` / `"network"` / `"cdrom"` / `"ramdisk"` / `"unknown"`。
    #[serde(default)]
    pub drive_kind: String,
    /// 粗略预估的阶段 1（文件名与文档正文建库）耗时（秒）。
    #[serde(default)]
    pub estimated_text_seconds: u64,
    /// 粗略预估的 Tantivy 索引落盘体积（字节）。
    pub estimated_index_bytes: u64,
    /// 粗略预估的后台图片 OCR 耗时（秒）。
    pub estimated_ocr_seconds: u64,
    /// 本次纯元数据干跑耗时（毫秒）。
    pub scan_ms: u64,
}

#[derive(Default)]
struct BucketAcc {
    files: usize,
    bytes: u64,
    images: usize,
}

/// 对 `target_dir` 执行零正文读取、零 OCR 的干跑体检，返回规模预估与大户明细。
pub fn inspect_dir(
    target_dir: &Path,
    rules: &IndexRules,
    opts: &InspectOptions,
) -> Result<InspectReport> {
    let start = Instant::now();
    let root = target_dir
        .canonicalize()
        .with_context(|| format!("目标目录不存在: {}", target_dir.display()))?;
    let effective_respect_gitignore = opts.respect_gitignore.unwrap_or(rules.respect_gitignore);
    let effective_ocr_enabled = opts.ocr_enabled.unwrap_or(true);
    let top_n = opts.top_n.max(1);

    let mut ignore = IgnoreMatcher::with_global_patterns(
        &root,
        effective_respect_gitignore,
        &rules.ignore_patterns,
    );

    let mut text_files = 0usize;
    let mut text_bytes = 0u64;
    let mut head_only_text_files = 0usize;
    let mut head_only_text_bytes = 0u64;
    let mut doc_files = 0usize;
    let mut doc_bytes = 0u64;
    let mut image_files = 0usize;
    let mut image_bytes = 0u64;

    let mut skipped_excluded_dirs = 0usize;
    let mut skipped_ignored_dirs = 0usize;
    let mut skipped_ignored_files = 0usize;
    let mut skipped_excluded_ext = 0usize;
    let mut skipped_secret = 0usize;
    let mut skipped_cloud = 0usize;
    let mut skipped_oversize = 0usize;
    let mut skipped_ocr_disabled = 0usize;
    let mut skipped_unsupported = 0usize;

    let mut dir_buckets: HashMap<PathBuf, BucketAcc> = HashMap::new();
    let mut ext_buckets: HashMap<String, (usize, u64)> = HashMap::new();
    let mut largest_files: Vec<FileSizeStat> = Vec::new();

    let mut it = WalkDir::new(&root).into_iter();
    while let Some(entry_res) = it.next() {
        let Ok(entry) = entry_res else {
            continue;
        };

        if rules.skip_cloud_placeholders && crate::cloud::dir_entry_is_cloud_placeholder(&entry) {
            skipped_cloud += 1;
            if entry.file_type().is_dir() {
                it.skip_current_dir();
            }
            continue;
        }

        let path = entry.path();
        if entry.depth() > 0 && entry.file_type().is_dir() {
            let name = entry.file_name().to_string_lossy();
            if rules.is_dir_excluded(&name) {
                skipped_excluded_dirs += 1;
                it.skip_current_dir();
                continue;
            }
            if ignore.is_ignored(path, true) {
                skipped_ignored_dirs += 1;
                it.skip_current_dir();
                continue;
            }
            continue;
        }

        if !entry.file_type().is_file() {
            continue;
        }

        if ignore.is_ignored(path, false) {
            skipped_ignored_files += 1;
            continue;
        }
        if crate::secret_guard::is_sensitive_path(path) {
            skipped_secret += 1;
            continue;
        }
        if rules.is_path_ext_excluded(path) {
            skipped_excluded_ext += 1;
            continue;
        }

        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let size = meta.len();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        let mode = if is_image(path) {
            if !effective_ocr_enabled {
                skipped_ocr_disabled += 1;
                continue;
            }
            if size > MAX_IMAGE_BYTES {
                skipped_oversize += 1;
                continue;
            }
            image_files += 1;
            image_bytes = image_bytes.saturating_add(size);
            "image"
        } else if crate::extract::is_extractable_with(path, rules) {
            let max_bytes = crate::extract::max_bytes_for_path(path, rules);
            if size > max_bytes {
                if crate::extract::is_head_only_text_candidate(path, size, rules) {
                    head_only_text_files += 1;
                    head_only_text_bytes = head_only_text_bytes.saturating_add(size);
                    "head-only"
                } else {
                    skipped_oversize += 1;
                    continue;
                }
            } else if crate::extract::is_plain_text_path_with(path, rules) {
                text_files += 1;
                text_bytes = text_bytes.saturating_add(size);
                "full"
            } else {
                doc_files += 1;
                doc_bytes = doc_bytes.saturating_add(size);
                "doc"
            }
        } else {
            skipped_unsupported += 1;
            continue;
        };

        let bucket_path = immediate_bucket_path(&root, path);
        let bucket = dir_buckets.entry(bucket_path).or_default();
        bucket.files += 1;
        bucket.bytes = bucket.bytes.saturating_add(size);
        if mode == "image" {
            bucket.images += 1;
        }

        let ext_key = if ext.is_empty() {
            "(none)".to_string()
        } else {
            ext.clone()
        };
        let ext_entry = ext_buckets.entry(ext_key).or_insert((0, 0));
        ext_entry.0 += 1;
        ext_entry.1 = ext_entry.1.saturating_add(size);

        largest_files.push(FileSizeStat {
            path: path.to_path_buf(),
            ext,
            bytes: size,
            mode: mode.to_string(),
        });
    }

    let mut all_dirs: Vec<DirBucketStat> = dir_buckets
        .into_iter()
        .map(|(path, acc)| DirBucketStat {
            path,
            files: acc.files,
            bytes: acc.bytes,
            images: acc.images,
        })
        .collect();

    all_dirs.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| b.bytes.cmp(&a.bytes)));
    let top_dirs_by_files: Vec<DirBucketStat> = all_dirs.iter().take(top_n).cloned().collect();

    let mut image_dirs: Vec<DirBucketStat> =
        all_dirs.into_iter().filter(|d| d.images > 0).collect();
    image_dirs.sort_by(|a, b| b.images.cmp(&a.images).then_with(|| b.bytes.cmp(&a.bytes)));
    image_dirs.truncate(top_n);

    largest_files.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    largest_files.truncate(top_n);

    let mut ext_breakdown: Vec<ExtBreakdownStat> = ext_buckets
        .into_iter()
        .map(|(ext, (files, bytes))| ExtBreakdownStat { ext, files, bytes })
        .collect();
    ext_breakdown.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| b.bytes.cmp(&a.bytes)));
    ext_breakdown.truncate(10);

    // 实测校准（schema v6 同时建立 content / content_chars / content_prefixes 三份倒排并落 STORED）：
    // 共享 OCR 批聚合后 Desktop 29.7 MB 源文本实测占 ~70.8 MB（约 2.38x）；头部样本按截取上限估算。
    let indexed_body_bytes = text_bytes
        .saturating_add(doc_bytes)
        .saturating_add((head_only_text_files as u64).saturating_mul(rules.head_only_text_bytes()));
    let estimated_index_bytes = indexed_body_bytes.saturating_mul(24) / 10;
    let estimated_ocr_seconds = if effective_ocr_enabled && image_files > 0 {
        let workers = DEFAULT_WORKERS.max(1) as u64;
        ((image_files as u64).saturating_mul(330)).div_ceil(1000 * workers)
    } else {
        0
    };
    let scan_ms = start.elapsed().as_millis() as u64;
    let total_indexable = text_files
        .saturating_add(head_only_text_files)
        .saturating_add(doc_files)
        .saturating_add(image_files);
    let estimated_text_seconds = if total_indexable == 0 {
        0
    } else {
        (scan_ms / 1000)
            .saturating_add(text_bytes / (24 * 1024 * 1024))
            .saturating_add(doc_bytes / (6 * 1024 * 1024))
            .saturating_add((total_indexable as u64) / 2500)
            .max(1)
    };
    let drive_kind = crate::volume::drive_kind(&root).to_string();

    Ok(InspectReport {
        target_dir: root,
        effective_respect_gitignore,
        effective_ocr_enabled,
        head_only_text_kb: rules.head_only_text_kb,
        text_files,
        text_bytes,
        head_only_text_files,
        head_only_text_bytes,
        doc_files,
        doc_bytes,
        image_files,
        image_bytes,
        skipped_excluded_dirs,
        skipped_ignored_dirs,
        skipped_ignored_files,
        skipped_excluded_ext,
        skipped_secret,
        skipped_cloud,
        skipped_oversize,
        skipped_ocr_disabled,
        skipped_unsupported,
        top_dirs_by_files,
        top_dirs_by_images: image_dirs,
        top_largest_files: largest_files,
        ext_breakdown,
        drive_kind,
        estimated_text_seconds,
        estimated_index_bytes,
        estimated_ocr_seconds,
        scan_ms,
    })
}

fn immediate_bucket_path(root: &Path, file: &Path) -> PathBuf {
    let Ok(rel) = file.strip_prefix(root) else {
        return root.to_path_buf();
    };
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return root.to_path_buf();
    };
    // 若后面还有其它组件，说明 first 是一级子目录；否则 file 直接挂在 root 下。
    if comps.next().is_some() {
        root.join(first.as_os_str())
    } else {
        root.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_dir_tallies_gitignore_head_only_ocr_and_secrets_accurately() -> Result<()> {
        let dir = tempfile::Builder::new().prefix("dowse-insp-").tempdir()?;
        let root = dir.path();

        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("ignored_dir")).unwrap();
        std::fs::create_dir_all(root.join("assets")).unwrap();

        std::fs::write(root.join(".gitignore"), "ignored_dir/\n*.tmp.txt\n")?;
        std::fs::write(root.join("src/main.rs"), "fn main() {}")?;
        std::fs::write(root.join("src/bundle.min.js"), "var a=1;")?;
        std::fs::write(root.join("node_modules/pkg/index.js"), "module.exports={}")?;
        std::fs::write(root.join("ignored_dir/gen.md"), "ignored")?;
        std::fs::write(root.join("scratch.tmp.txt"), "ignored file")?;
        std::fs::write(root.join(".env"), "SECRET=1")?;
        std::fs::write(root.join("assets/shot.png"), b"png-bytes")?;

        let big_csv = root.join("huge.csv");
        let f = std::fs::File::create(&big_csv)?;
        f.set_len(2 * 1024 * 1024)?;
        drop(f);

        let rules = IndexRules {
            ignore_patterns: vec!["*.min.js".into()],
            max_text_file_mb: Some(1),
            head_only_text_kb: 32,
            ..IndexRules::default()
        };

        let with_ocr = inspect_dir(root, &rules, &InspectOptions::default())?;
        assert!(with_ocr.effective_respect_gitignore);
        assert!(with_ocr.effective_ocr_enabled);
        assert_eq!(with_ocr.text_files, 2); // src/main.rs + .gitignore
        assert_eq!(with_ocr.head_only_text_files, 1); // huge.csv
        assert_eq!(with_ocr.image_files, 1); // assets/shot.png
        assert_eq!(with_ocr.skipped_excluded_dirs, 1); // node_modules
        assert_eq!(with_ocr.skipped_ignored_dirs, 1); // ignored_dir
        assert_eq!(with_ocr.skipped_ignored_files, 2); // bundle.min.js + scratch.tmp.txt
        assert_eq!(with_ocr.skipped_secret, 1); // .env
        assert_eq!(with_ocr.top_dirs_by_images.len(), 1);
        assert_eq!(with_ocr.top_largest_files[0].mode, "head-only");
        assert!(!with_ocr.drive_kind.is_empty());
        assert!(with_ocr.estimated_text_seconds >= 1);

        let no_ocr = inspect_dir(
            root,
            &rules,
            &InspectOptions {
                ocr_enabled: Some(false),
                ..InspectOptions::default()
            },
        )?;
        assert!(!no_ocr.effective_ocr_enabled);
        assert_eq!(no_ocr.image_files, 0);
        assert_eq!(no_ocr.skipped_ocr_disabled, 1);
        assert!(no_ocr.top_dirs_by_images.is_empty());
        Ok(())
    }
}
