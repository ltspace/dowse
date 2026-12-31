//! `.gitignore` 与 `.dowseignore` 规则解析与匹配器（零外部依赖）。
//!
//! 设计目标：
//! - 支持标准 `.gitignore` 语义：注释（`#`）、空行、取反（`!`）、末尾斜杠仅匹配目录
//!   （`dir/`）、锚定路径（`/foo` 或 `a/b`）与任意层级文件名匹配（`*.csv`）、`**`
//!   多级通配（`**/foo`、`a/**/b`、`foo/**`）、`?` 与 `[...]` 字符类；
//! - 支持 `.dowseignore`：语法与 `.gitignore` 完全一致，**始终生效**（不受
//!   `respect_gitignore` 开关影响），且同一目录内优先级高于 `.gitignore`（后加载，
//!   可用 `!keep.csv` 反向放行被 `.gitignore` 忽略的文件，或额外排除未被 Git 忽略
//!   的本地大数据文件）；
//! - 严格遵循 Git "父目录一旦被忽略，子树不再下钻 / 子路径不可用 `!` 救回" 的原则，
//!   保证 `walkdir` 剪枝、NTFS MFT 枚举、启动对账与实时监听四条路径口径 100% 一致。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// 单条解析后的 ignore 规则。
#[derive(Debug, Clone, PartialEq, Eq)]
struct IgnoreRule {
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

/// 按目录懒加载并缓存 `.gitignore` / `.dowseignore` 规则的匹配器。
///
/// 每次扫描/对账/批处理创建一个实例即可：同一批路径共享目录规则缓存，避免重复读盘。
pub(crate) struct IgnoreMatcher {
    scope_root: PathBuf,
    respect_gitignore: bool,
    global_rules: Vec<IgnoreRule>,
    cache: HashMap<PathBuf, Vec<IgnoreRule>>,
}

impl IgnoreMatcher {
    /// 构造基于 `root` 的匹配器。
    ///
    /// 当 `respect_gitignore` 为 `true` 时，会从规范化后的 `root` 向上回溯查找最近的
    /// `.git` 所在仓库根目录作为 `scope_root`：这样即使用户只索引某个仓库的子目录
    /// （如 `repo/src`），仓库根目录下的 `.gitignore` 与 `.dowseignore` 也能生效；
    /// 若不在 Git 仓内，则以 `root` 自身为边界（支持非 Git 目录里的 `.gitignore` /
    /// `.dowseignore`）。
    #[cfg(test)]
    pub(crate) fn new(root: &Path, respect_gitignore: bool) -> Self {
        Self::with_global_patterns(root, respect_gitignore, &[])
    }

    /// 构造带全局 `ignore_patterns` 基础层的匹配器：全局模式先于各目录 `.gitignore` 与
    /// `.dowseignore` 评估，因此局部 `.dowseignore` 仍可通过 `!` 反选放行特定文件。
    pub(crate) fn with_global_patterns(
        root: &Path,
        respect_gitignore: bool,
        global_patterns: &[String],
    ) -> Self {
        let normalized_root = crate::meta::best_effort_normalize(root);
        let scope_root = if respect_gitignore {
            find_enclosing_git_root(&normalized_root).unwrap_or(normalized_root)
        } else {
            normalized_root
        };
        let global_rules = if global_patterns.is_empty() {
            Vec::new()
        } else {
            parse_ignore_file(&global_patterns.join("\n"))
        };
        Self {
            scope_root,
            respect_gitignore,
            global_rules,
            cache: HashMap::new(),
        }
    }

    /// 判断 `path`（`is_dir` 表示它本身是否为目录）是否应被忽略。
    pub(crate) fn is_ignored(&mut self, path: &Path, is_dir: bool) -> bool {
        let normalized = crate::meta::best_effort_normalize(path);
        let Ok(rel) = normalized.strip_prefix(&self.scope_root) else {
            return false;
        };
        let mut comps: Vec<String> = Vec::new();
        let mut raw_comps: Vec<String> = Vec::new();
        for comp in rel.components() {
            if let Component::Normal(name) = comp {
                let raw = name.to_string_lossy().into_owned();
                #[cfg(windows)]
                let folded = raw.to_lowercase();
                #[cfg(not(windows))]
                let folded = raw.clone();
                comps.push(folded);
                raw_comps.push(raw);
            }
        }
        if comps.is_empty() {
            return false;
        }

        // 先检查所有严格祖先目录：一旦任一祖先目录被忽略，其后代文件/目录一律忽略
        // （与 Git 语义及 walkdir 目录剪枝保持一致）。
        for depth in 1..comps.len() {
            if self.eval_path(&comps[..depth], &raw_comps[..depth], true) {
                return true;
            }
        }
        self.eval_path(&comps, &raw_comps, is_dir)
    }

    fn eval_path(&mut self, comps: &[String], raw_comps: &[String], is_dir: bool) -> bool {
        let mut ignored = false;
        let full_rel = comps.join("/");
        let basename = &comps[comps.len() - 1];
        for rule in &self.global_rules {
            if rule.dir_only && !is_dir {
                continue;
            }
            let target = if rule.anchored {
                full_rel.as_str()
            } else {
                basename.as_str()
            };
            if glob_match(&rule.pattern, target) {
                ignored = !rule.negated;
            }
        }

        let mut dir = self.scope_root.clone();

        for d in 0..comps.len() {
            self.ensure_dir_loaded(&dir);
            if let Some(rules) = self.cache.get(&dir)
                && !rules.is_empty()
            {
                let sub_rel = comps[d..].join("/");
                for rule in rules {
                    if rule.dir_only && !is_dir {
                        continue;
                    }
                    let target = if rule.anchored {
                        sub_rel.as_str()
                    } else {
                        basename.as_str()
                    };
                    if glob_match(&rule.pattern, target) {
                        ignored = !rule.negated;
                    }
                }
            }
            if d + 1 < raw_comps.len() {
                dir.push(&raw_comps[d]);
            }
        }

        ignored
    }

    /// 从目录 `start` 开始逐层往下扫；它本身或某个上级目录被忽略时返回 `None`。
    pub(crate) fn enter(mut self, start: &Path) -> Option<DirIgnore> {
        let mut ignore = DirIgnore {
            respect_gitignore: self.respect_gitignore,
            in_scope: true,
            global: Arc::new(std::mem::take(&mut self.global_rules)),
            rel: String::new(),
            levels: None,
        };
        let normalized = crate::meta::best_effort_normalize(start);
        let Ok(rel) = normalized.strip_prefix(&self.scope_root) else {
            ignore.in_scope = false;
            return Some(ignore);
        };
        let mut dir = self.scope_root.clone();
        for comp in rel.components() {
            let Component::Normal(name) = comp else {
                continue;
            };
            self.ensure_dir_loaded(&dir);
            ignore.push_rules(self.cache.remove(&dir).unwrap_or_default());
            let name_text = name.to_string_lossy();
            if ignore.is_ignored(&name_text, true) {
                return None;
            }
            ignore = ignore.child(&name_text);
            dir.push(name);
        }
        Some(ignore)
    }

    fn ensure_dir_loaded(&mut self, dir: &Path) {
        if self.cache.contains_key(dir) {
            return;
        }
        let mut rules = Vec::new();
        if self.respect_gitignore
            && let Ok(content) = std::fs::read_to_string(dir.join(".gitignore"))
        {
            rules.extend(parse_ignore_file(&content));
        }
        // `.dowseignore` 始终生效，且后加载以覆盖同目录下的 `.gitignore`。
        if let Ok(content) = std::fs::read_to_string(dir.join(".dowseignore")) {
            rules.extend(parse_ignore_file(&content));
        }
        self.cache.insert(dir.to_path_buf(), rules);
    }
}

/// 一个目录里生效的忽略规则。扫描时跟着目录往下传，结论与
/// [`IgnoreMatcher::is_ignored`] 一致，前提是被忽略的目录不再往下走。
#[derive(Clone)]
pub(crate) struct DirIgnore {
    respect_gitignore: bool,
    /// 不在作用域内的目录什么都不忽略。
    in_scope: bool,
    global: Arc<Vec<IgnoreRule>>,
    /// 这个目录相对作用域起点的路径，以 `/` 结尾；起点本身为空。
    rel: String,
    levels: Option<Arc<Level>>,
}

/// 某一层目录的忽略文件。
struct Level {
    /// 这一层目录的路径占 [`DirIgnore::rel`] 开头多少字节。
    rel_len: usize,
    rules: Vec<IgnoreRule>,
    parent: Option<Arc<Level>>,
}

fn fold_case(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

impl DirIgnore {
    /// 读入目录 `dir` 自己的忽略文件。`names` 是目录里的全部名字，没有就不去试着打开。
    pub(crate) fn load<'a>(&mut self, dir: &Path, names: impl Iterator<Item = &'a str>) {
        if !self.in_scope {
            return;
        }
        let (mut git, mut dowse) = (false, false);
        for name in names {
            let same =
                |file: &str| name == file || (cfg!(windows) && name.eq_ignore_ascii_case(file));
            git |= self.respect_gitignore && same(".gitignore");
            dowse |= same(".dowseignore");
        }
        let mut rules = Vec::new();
        // `.dowseignore` 后加载，好覆盖同目录的 `.gitignore`。
        for (present, file) in [(git, ".gitignore"), (dowse, ".dowseignore")] {
            if present && let Ok(content) = std::fs::read_to_string(dir.join(file)) {
                rules.extend(parse_ignore_file(&content));
            }
        }
        self.push_rules(rules);
    }

    fn push_rules(&mut self, rules: Vec<IgnoreRule>) {
        if !rules.is_empty() {
            self.levels = Some(Arc::new(Level {
                rel_len: self.rel.len(),
                rules,
                parent: self.levels.take(),
            }));
        }
    }

    /// 子目录 `name` 继承的规则。
    pub(crate) fn child(&self, name: &str) -> Self {
        let mut child = self.clone();
        child.rel.push_str(&fold_case(name));
        child.rel.push('/');
        child
    }

    /// 目录里名为 `name` 的条目是否被忽略。
    pub(crate) fn is_ignored(&self, name: &str, is_dir: bool) -> bool {
        if !self.in_scope || (self.levels.is_none() && self.global.is_empty()) {
            return false;
        }
        let path = format!("{}{}", self.rel, fold_case(name));
        let basename = &path[self.rel.len()..];
        // 后面的规则说了算，所以倒着找，第一条匹配的就是结论。
        let verdict = |rules: &[IgnoreRule], rel_len: usize| {
            rules
                .iter()
                .rev()
                .filter(|rule| is_dir || !rule.dir_only)
                .find(|rule| {
                    let target = if rule.anchored {
                        &path[rel_len..]
                    } else {
                        basename
                    };
                    glob_match(&rule.pattern, target)
                })
                .map(|rule| !rule.negated)
        };
        let mut level = self.levels.as_deref();
        while let Some(current) = level {
            if let Some(ignored) = verdict(&current.rules, current.rel_len) {
                return ignored;
            }
            level = current.parent.as_deref();
        }
        verdict(&self.global, 0).unwrap_or(false)
    }
}

fn find_enclosing_git_root(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

/// 解析 `.gitignore` / `.dowseignore` 文件文本。
fn parse_ignore_file(content: &str) -> Vec<IgnoreRule> {
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut rules = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line = trim_unescaped_trailing_spaces(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (negated, rest) = if let Some(after_bang) = line.strip_prefix('!') {
            (true, after_bang)
        } else {
            (false, line)
        };
        if rest.is_empty() {
            continue;
        }

        let dir_only = rest.ends_with('/');
        let rest = rest.trim_end_matches('/');
        if rest.is_empty() {
            continue;
        }

        let (anchored, pat) = if let Some(after_slash) = rest.strip_prefix('/') {
            let trimmed = after_slash.trim_start_matches('/');
            (true, trimmed)
        } else if rest.contains('/') {
            (true, rest)
        } else {
            (false, rest)
        };
        if pat.is_empty() {
            continue;
        }

        #[cfg(windows)]
        let pattern = pat.to_lowercase();
        #[cfg(not(windows))]
        let pattern = pat.to_string();

        rules.push(IgnoreRule {
            pattern,
            negated,
            dir_only,
            anchored,
        });
    }
    rules
}

/// 剥除行尾未被反斜杠转义的空格（保留 `\ ` 形式）。
fn trim_unescaped_trailing_spaces(line: &str) -> &str {
    let mut end = 0usize;
    let mut iter = line.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if ch == '\\' {
            if let Some((next_idx, next_ch)) = iter.next() {
                end = next_idx + next_ch.len_utf8();
            } else {
                end = idx + ch.len_utf8();
            }
        } else if ch != ' ' {
            end = idx + ch.len_utf8();
        }
    }
    &line[..end]
}

/// 支持 `*`、`?`、`[...]`、`\` 转义以及 `**` 跨段匹配的 gitignore 路径 glob 匹配。
fn glob_match(pattern: &str, text: &str) -> bool {
    let pat_segs: Vec<&str> = pattern.split('/').collect();
    let txt_segs: Vec<&str> = text.split('/').collect();
    let m = pat_segs.len();
    let n = txt_segs.len();

    // dp[i][j]: pat_segs[..i] 是否能匹配 txt_segs[..j]。
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;

    for i in 1..=m {
        let pat_seg = pat_segs[i - 1];
        let is_trailing_double_star = i == m && pat_seg == "**" && m >= 2;

        if pat_seg == "**" {
            // `foo/**` 匹配 foo 目录内部文件/子目录（至少 1 段），不匹配 `foo` 本身；
            // 其余位置的 `**`（如 `**/foo`、`a/**/b`）可匹配 0 个或多个路径段。
            if !is_trailing_double_star {
                dp[i][0] = dp[i - 1][0];
            }
            for j in 1..=n {
                dp[i][j] =
                    dp[i][j - 1] || (!is_trailing_double_star && dp[i - 1][j]) || dp[i - 1][j - 1];
            }
        } else {
            for j in 1..=n {
                if dp[i - 1][j - 1] && segment_glob_match(pat_seg, txt_segs[j - 1]) {
                    dp[i][j] = true;
                }
            }
        }
    }

    dp[m][n]
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClassItem {
    Single(char),
    Range(char, char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GlobToken {
    Star,
    Any,
    Char(char),
    Class {
        negated: bool,
        items: Vec<ClassItem>,
    },
}

fn tokenize_segment_glob(pat: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pat.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut i = 0usize;

    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if i + 1 < chars.len() {
                    tokens.push(GlobToken::Char(chars[i + 1]));
                    i += 2;
                } else {
                    tokens.push(GlobToken::Char('\\'));
                    i += 1;
                }
            }
            '*' => {
                // 连续 `*` 在段内等价于单个 `*`，减少 DP 状态无意义膨胀。
                if !matches!(tokens.last(), Some(GlobToken::Star)) {
                    tokens.push(GlobToken::Star);
                }
                i += 1;
            }
            '?' => {
                tokens.push(GlobToken::Any);
                i += 1;
            }
            '[' => {
                if let Some((token, next_i)) = parse_char_class(&chars, i) {
                    tokens.push(token);
                    i = next_i;
                } else {
                    tokens.push(GlobToken::Char('['));
                    i += 1;
                }
            }
            c => {
                tokens.push(GlobToken::Char(c));
                i += 1;
            }
        }
    }

    tokens
}

fn parse_char_class(chars: &[char], open_idx: usize) -> Option<(GlobToken, usize)> {
    let mut i = open_idx + 1;
    if i >= chars.len() {
        return None;
    }
    let mut negated = false;
    if matches!(chars[i], '!' | '^') {
        negated = true;
        i += 1;
    }

    let mut items = Vec::new();
    let first_item_idx = i;
    while i < chars.len() {
        if chars[i] == ']' && i > first_item_idx {
            return Some((GlobToken::Class { negated, items }, i + 1));
        }
        let ch = if chars[i] == '\\' && i + 1 < chars.len() {
            i += 1;
            chars[i]
        } else {
            chars[i]
        };
        i += 1;

        // 检查是否为 `a-z` 范围表达式。
        if i + 1 < chars.len() && chars[i] == '-' && chars[i + 1] != ']' {
            let end_ch = if chars[i + 1] == '\\' && i + 2 < chars.len() {
                let c = chars[i + 2];
                i += 3;
                c
            } else {
                let c = chars[i + 1];
                i += 2;
                c
            };
            items.push(ClassItem::Range(ch, end_ch));
        } else {
            items.push(ClassItem::Single(ch));
        }
    }

    None
}

fn match_char_class(negated: bool, items: &[ClassItem], ch: char) -> bool {
    let matched = items.iter().any(|item| match *item {
        ClassItem::Single(c) => c == ch,
        ClassItem::Range(lo, hi) => lo <= ch && ch <= hi,
    });
    if negated { !matched } else { matched }
}

fn segment_glob_match(pat: &str, txt: &str) -> bool {
    let tokens = tokenize_segment_glob(pat);
    let tchars: Vec<char> = txt.chars().collect();
    let m = tokens.len();
    let n = tchars.len();

    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;

    for i in 1..=m {
        if tokens[i - 1] == GlobToken::Star {
            dp[i][0] = dp[i - 1][0];
            for j in 1..=n {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            }
        } else {
            for j in 1..=n {
                if !dp[i - 1][j - 1] {
                    continue;
                }
                let ok = match &tokens[i - 1] {
                    GlobToken::Star => unreachable!(),
                    GlobToken::Any => true,
                    GlobToken::Char(c) => *c == tchars[j - 1],
                    GlobToken::Class { negated, items } => {
                        match_char_class(*negated, items, tchars[j - 1])
                    }
                };
                dp[i][j] = ok;
            }
        }
    }

    dp[m][n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitignore_patterns_comments_bom_and_negation() {
        let dir = tempfile::Builder::new()
            .prefix("dowse-ig-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        std::fs::write(
            root.join(".gitignore"),
            "\u{FEFF}# 注释\r\n\r\n*.csv\n/root_only.log\n!keep.csv\ndist/\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("dist")).unwrap();

        let mut m = IgnoreMatcher::new(root, true);
        assert!(m.is_ignored(&root.join("data.csv"), false));
        assert!(m.is_ignored(&root.join("sub/data.csv"), false));
        assert!(!m.is_ignored(&root.join("keep.csv"), false));
        assert!(!m.is_ignored(&root.join("sub/keep.csv"), false));
        assert!(m.is_ignored(&root.join("root_only.log"), false));
        assert!(!m.is_ignored(&root.join("sub/root_only.log"), false));
        assert!(m.is_ignored(&root.join("dist"), true));
        assert!(!m.is_ignored(&root.join("dist"), false), "dist/ 仅匹配目录");
        // 父目录被忽略时，子文件即使看似未匹配或有否定规则也一并忽略
        assert!(m.is_ignored(&root.join("dist/bundle.js"), false));
    }

    #[test]
    fn dowseignore_overrides_gitignore_and_works_when_gitignore_disabled() {
        let dir = tempfile::Builder::new()
            .prefix("dowse-di-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), "*.log\n!important.log\n").unwrap();
        std::fs::write(root.join(".dowseignore"), "!debug.log\n*.csv\n").unwrap();

        // respect_gitignore = true 时：.dowseignore 后加载，!debug.log 覆盖 .gitignore，*.csv 也忽略
        let mut with_git = IgnoreMatcher::new(root, true);
        assert!(with_git.is_ignored(&root.join("run.log"), false));
        assert!(!with_git.is_ignored(&root.join("debug.log"), false));
        assert!(!with_git.is_ignored(&root.join("important.log"), false));
        assert!(with_git.is_ignored(&root.join("dump.csv"), false));

        // respect_gitignore = false 时：忽略 .gitignore，但 .dowseignore 仍然生效
        let mut without_git = IgnoreMatcher::new(root, false);
        assert!(!without_git.is_ignored(&root.join("run.log"), false));
        assert!(without_git.is_ignored(&root.join("dump.csv"), false));
    }

    #[test]
    fn nested_ignore_files_and_double_star_globs() {
        let dir = tempfile::Builder::new()
            .prefix("dowse-nested-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b/c")).unwrap();
        std::fs::create_dir_all(root.join("pkg/gen")).unwrap();
        std::fs::write(
            root.join(".gitignore"),
            "**/gen/\na/**/c/*.txt\noutputs/**\n",
        )
        .unwrap();
        std::fs::write(root.join("a/b/.dowseignore"), "!keep.txt\n").unwrap();

        let mut m = IgnoreMatcher::new(root, true);
        assert!(m.is_ignored(&root.join("pkg/gen"), true));
        assert!(m.is_ignored(&root.join("pkg/gen/auto.ts"), false));
        assert!(m.is_ignored(&root.join("a/b/c/drop.txt"), false));
        assert!(!m.is_ignored(&root.join("a/b/c/keep.txt"), false));
        // outputs/** 匹配目录内部，不直接匹配名为 outputs 的文件或空目录自身
        assert!(!m.is_ignored(&root.join("outputs"), true));
        assert!(m.is_ignored(&root.join("outputs/report.csv"), false));
    }

    #[test]
    fn subdirectory_of_git_repo_inherits_repo_root_gitignore() {
        let dir = tempfile::Builder::new()
            .prefix("dowse-subroot-")
            .tempdir()
            .unwrap();
        let repo = dir.path();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("crates/app")).unwrap();
        std::fs::write(
            repo.join(".gitignore"),
            "*.tmp\n/crates/app/local_dump.json\n",
        )
        .unwrap();

        let sub = repo.join("crates/app");
        let mut m = IgnoreMatcher::new(&sub, true);
        assert!(m.is_ignored(&sub.join("scratch.tmp"), false));
        assert!(m.is_ignored(&sub.join("local_dump.json"), false));
        assert!(!m.is_ignored(&sub.join("main.rs"), false));
    }

    #[test]
    fn glob_char_classes_escapes_and_trailing_spaces() {
        let rules = parse_ignore_file("part-[0-9].csv\nfoo\\ .txt   \n\\#hash.md\n");
        assert_eq!(rules.len(), 3);
        assert!(glob_match(&rules[0].pattern, "part-3.csv"));
        assert!(!glob_match(&rules[0].pattern, "part-a.csv"));
        assert!(glob_match(&rules[1].pattern, "foo .txt"));
        assert!(!glob_match(&rules[1].pattern, "foo .txt   "));
        assert!(glob_match(&rules[2].pattern, "#hash.md"));
    }

    #[test]
    fn global_ignore_patterns_apply_and_can_be_overridden_by_dowseignore() {
        let dir = tempfile::Builder::new()
            .prefix("dowse-global-ig-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::write(root.join(".dowseignore"), "!package-lock.json\n").unwrap();

        let globals = vec![
            "*.min.js".to_string(),
            "Cargo.lock".to_string(),
            "package-lock.json".to_string(),
            "dist/".to_string(),
        ];
        let mut m = IgnoreMatcher::with_global_patterns(root, true, &globals);
        assert!(m.is_ignored(&root.join("sub/app.min.js"), false));
        assert!(m.is_ignored(&root.join("Cargo.lock"), false));
        assert!(m.is_ignored(&root.join("dist"), true));
        assert!(m.is_ignored(&root.join("dist/bundle.js"), false));
        // 局部 `.dowseignore` 中的 `!package-lock.json` 应能放行全局忽略模式
        assert!(!m.is_ignored(&root.join("package-lock.json"), false));
    }
}
