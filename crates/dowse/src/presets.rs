//! 内置与可分享的 JSON 规则预设（[`RulePreset`]）。
//!
//! 让用户既能一键套用经过验证的避坑模板（如研发多仓、文档归档、混合工作区），
//! 又能把自己调顺的规则导出成单文件 `.json` 分享给他人或按需微调，零新增外部依赖。

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::meta::RootOptions;
use crate::rules::IndexRules;

/// 单文件可分享的索引规则预设包。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePreset {
    /// 预设短名称（如 `"code-workspace"`、`"docs-archive"`）。
    pub name: String,
    /// 适用场景与设计取舍说明。
    #[serde(default)]
    pub description: String,
    /// 全局索引规则配置。
    #[serde(default)]
    pub rules: IndexRules,
    /// 新增/配置根目录时建议搭配的默认根级策略（`.gitignore` 与 OCR 开关）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_root_options: Option<RootOptions>,
}

const CODE_EXCLUDE_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    ".venv",
    "__pycache__",
    "dist",
    "build",
    "out",
    "outputs",
    "artifacts",
    "coverage",
    "vendor",
    "vite-cache",
];

const CODE_IGNORE_PATTERNS: &[&str] = &[
    "*.min.js",
    "*.min.css",
    "*.map",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "Cargo.lock",
];

fn to_strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// 返回全部内置精选预设（直接编入二进制，离线可用）。
pub fn builtin_presets() -> Vec<RulePreset> {
    vec![
        RulePreset {
            name: "code-workspace".to_string(),
            description: crate::i18n::tr_str("多仓研发工作区：尊重 .gitignore，屏蔽构建产物与锁文件，纯文本上限 2 MB（超限 CSV/JSON 仅索引前 32 KB 头部），默认建议关闭图片 OCR").to_string(),
            rules: IndexRules {
                exclude_dirs: to_strings(CODE_EXCLUDE_DIRS),
                exclude_exts: Vec::new(),
                ignore_patterns: to_strings(CODE_IGNORE_PATTERNS),
                extra_text_exts: Vec::new(),
                max_file_mb: 20,
                max_text_file_mb: Some(2),
                head_only_text_kb: 32,
                skip_cloud_placeholders: true,
                respect_gitignore: true,
                ..IndexRules::default()
            },
            default_root_options: Some(RootOptions {
                respect_gitignore: Some(true),
                ocr_enabled: Some(false),
                ..Default::default()
            }),
        },
        RulePreset {
            name: "docs-archive".to_string(),
            description: crate::i18n::tr_str("文档与截图资料库：开启图片与扫描件 PDF 离线 OCR，不依赖 .gitignore，保留 20 MB 文档上限与 32 KB 超限文本头部索引").to_string(),
            rules: IndexRules {
                respect_gitignore: false,
                ..IndexRules::default()
            },
            default_root_options: Some(RootOptions {
                respect_gitignore: Some(false),
                ocr_enabled: Some(true),
                ..Default::default()
            }),
        },
        RulePreset {
            name: "hybrid".to_string(),
            description: crate::i18n::tr_str("混合工作区：兼顾代码仓与日常文档/截图，屏蔽常见构建产物与锁文件、纯文本上限 2 MB（超限仅索头部），默认开启 OCR 与 .gitignore").to_string(),
            rules: IndexRules {
                exclude_dirs: to_strings(CODE_EXCLUDE_DIRS),
                exclude_exts: Vec::new(),
                ignore_patterns: to_strings(CODE_IGNORE_PATTERNS),
                extra_text_exts: Vec::new(),
                max_file_mb: 20,
                max_text_file_mb: Some(2),
                head_only_text_kb: 32,
                skip_cloud_placeholders: true,
                respect_gitignore: true,
                ..IndexRules::default()
            },
            default_root_options: Some(RootOptions {
                respect_gitignore: Some(true),
                ocr_enabled: Some(true),
                ..Default::default()
            }),
        },
        RulePreset {
            name: "minimal-clean".to_string(),
            description: crate::i18n::tr_str("极简无噪研发工作区：在 code-workspace 基础上彻底排除 csv/tsv/log 数据与日志文件，仅索引源码与设计文档").to_string(),
            rules: IndexRules {
                exclude_dirs: to_strings(CODE_EXCLUDE_DIRS),
                exclude_exts: to_strings(&["csv", "tsv", "log"]),
                ignore_patterns: to_strings(CODE_IGNORE_PATTERNS),
                extra_text_exts: Vec::new(),
                max_file_mb: 20,
                max_text_file_mb: Some(2),
                head_only_text_kb: 32,
                skip_cloud_placeholders: true,
                respect_gitignore: true,
                ..IndexRules::default()
            },
            default_root_options: Some(RootOptions {
                respect_gitignore: Some(true),
                ocr_enabled: Some(false),
                ..Default::default()
            }),
        },
    ]
}

/// 按名称查找内置预设（大小写不敏感）。
pub fn find_builtin_preset(name: &str) -> Option<RulePreset> {
    let target = name.trim();
    builtin_presets()
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(target))
}

/// 以增量合并方式把 `incoming` 并入 `base`：列表类字段（`exclude_dirs`、`exclude_exts`、
/// `ignore_patterns`、`extra_text_exts`）取保序并集去重，标量配置采用 `incoming` 的值
/// （`max_text_file_mb` 仅在 `Some` 时覆盖）。`save_every_min` 和 `read_threads`
/// 跟收录什么无关，保持不变。
pub fn merge_rules(base: &IndexRules, incoming: &IndexRules) -> IndexRules {
    let mut merged = base.clone();
    merged
        .exclude_dirs
        .extend(incoming.exclude_dirs.iter().cloned());
    merged
        .exclude_exts
        .extend(incoming.exclude_exts.iter().cloned());
    merged
        .ignore_patterns
        .extend(incoming.ignore_patterns.iter().cloned());
    merged
        .extra_text_exts
        .extend(incoming.extra_text_exts.iter().cloned());
    merged.max_file_mb = incoming.max_file_mb;
    if incoming.max_text_file_mb.is_some() {
        merged.max_text_file_mb = incoming.max_text_file_mb;
    }
    merged.head_only_text_kb = incoming.head_only_text_kb;
    merged.skip_cloud_placeholders = incoming.skip_cloud_placeholders;
    merged.respect_gitignore = incoming.respect_gitignore;
    merged.normalize();
    merged
}

/// 把规则预设导出为易读的格式化 JSON 文件（必要时自动创建父目录）。
pub fn export_preset_to_file(path: &Path, preset: &RulePreset) -> Result<()> {
    let mut normalized = preset.clone();
    normalized.rules.normalize();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| tr!("创建预设导出目录失败: {}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(&normalized)
        .context(crate::i18n::tr_str("序列化规则预设失败"))?;
    std::fs::write(path, bytes).with_context(|| tr!("写入预设文件失败: {}", path.display()))?;
    Ok(())
}

/// 从 JSON 文件读取规则预设。
///
/// 既支持完整的 [`RulePreset`] 格式（含 `name` / `description` / `rules`），
/// 也兼容直接导入一份裸 `index-rules.json`（缺少 `rules` 字段时自动按 `IndexRules` 解析并包装）。
pub fn load_preset_from_file(path: &Path) -> Result<RulePreset> {
    let bytes = std::fs::read(path).with_context(|| tr!("读取预设文件失败: {}", path.display()))?;
    let val: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| tr!("预设文件不是合法 JSON: {}", path.display()))?;

    let mut preset = if val.get("rules").is_some() {
        serde_json::from_value::<RulePreset>(val)
            .with_context(|| tr!("解析预设结构失败: {}", path.display()))?
    } else {
        let rules = serde_json::from_value::<IndexRules>(val)
            .with_context(|| tr!("解析裸规则 JSON 失败: {}", path.display()))?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("imported")
            .to_string();
        RulePreset {
            name,
            description: crate::i18n::tr_str("从规则文件导入").to_string(),
            rules,
            default_root_options: None,
        }
    };
    preset.rules.normalize();
    Ok(preset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_presets_lookup_and_defaults_are_valid() {
        let list = builtin_presets();
        assert!(list.len() >= 4);
        let cw = find_builtin_preset("CODE-WORKSPACE").expect("大小写不敏感查找应命中");
        assert!(cw.rules.exclude_dirs.iter().any(|d| d == "dist"));
        assert!(cw.rules.ignore_patterns.iter().any(|p| p == "*.min.js"));
        assert_eq!(cw.rules.max_text_file_mb, Some(2));
        assert_eq!(cw.rules.head_only_text_kb, 32);
        assert_eq!(
            cw.default_root_options,
            Some(RootOptions {
                respect_gitignore: Some(true),
                ocr_enabled: Some(false),
                ..Default::default()
            })
        );
    }

    #[test]
    fn merge_rules_unions_lists_without_duplicates() {
        let base = IndexRules {
            exclude_dirs: vec!["node_modules".into(), "custom_keep".into()],
            exclude_exts: vec!["tmp".into()],
            ignore_patterns: vec!["*.bak".into()],
            extra_text_exts: vec!["mdx".into()],
            ..IndexRules::default()
        };
        let cw = find_builtin_preset("code-workspace").unwrap().rules;
        let merged = merge_rules(&base, &cw);
        assert!(merged.exclude_dirs.iter().any(|d| d == "custom_keep"));
        assert!(merged.exclude_dirs.iter().any(|d| d == "dist"));
        assert_eq!(
            merged
                .exclude_dirs
                .iter()
                .filter(|d| *d == "node_modules")
                .count(),
            1
        );
        assert!(merged.ignore_patterns.iter().any(|p| p == "*.bak"));
        assert!(merged.ignore_patterns.iter().any(|p| p == "Cargo.lock"));
        assert!(merged.extra_text_exts.iter().any(|e| e == "mdx"));
    }

    #[test]
    fn export_and_import_preset_and_raw_rules_round_trip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let preset_path = dir.path().join("sub/my-preset.json");
        let preset = find_builtin_preset("minimal-clean").unwrap();
        export_preset_to_file(&preset_path, &preset)?;

        let loaded = load_preset_from_file(&preset_path)?;
        assert_eq!(loaded.name, "minimal-clean");
        assert_eq!(loaded.rules, preset.rules);
        assert_eq!(loaded.default_root_options, preset.default_root_options);

        // 也应兼容直接导入一份裸 IndexRules JSON（不含外层 rules 包装）。
        let raw_path = dir.path().join("raw-rules.json");
        let raw_rules = IndexRules {
            exclude_exts: vec!["csv".into()],
            ignore_patterns: vec!["*.dump".into()],
            ..IndexRules::default()
        };
        std::fs::write(&raw_path, serde_json::to_vec_pretty(&raw_rules)?)?;
        let from_raw = load_preset_from_file(&raw_path)?;
        assert_eq!(from_raw.name, "raw-rules");
        assert_eq!(from_raw.rules.exclude_exts, vec!["csv"]);
        assert_eq!(from_raw.rules.ignore_patterns, vec!["*.dump"]);
        assert!(from_raw.default_root_options.is_none());
        Ok(())
    }
}
