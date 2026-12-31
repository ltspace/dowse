//! 查询串里的内联操作符解析。
//!
//! 三端（CLI / GUI / MCP）共用同一个查询字符串入口，所以把 `path:`、`mtime:`、
//! `size:`、`OR`、`NOT`/`-` 这些操作符直接做进查询串里，任何一端都零接线自动获益。
//! tantivy 自带的 `QueryParser` 只懂"字段:词"这类文本查询，不认识我们的日期 /
//! 体积 / 路径语义，也没法表达"AND 优先级高于 OR"的分组；因此这里单独放一层
//! **纯字符串解析**：只把查询串拆成结构化的 [`Parsed`]，完全不碰 tantivy、不碰
//! 索引，好离线单测、也好独立演进。真正把结构翻译成 tantivy 查询在 `searcher.rs`。
//!
//! 向后兼容是硬约束：不含任何操作符的查询必须和从前逐字节一致地走老路径。为此
//! [`parse`] 一旦发现整串里没有任何操作符，就把 [`Parsed::has_operators`] 置 false、
//! 不做任何结构化拆分，让调用方把**原始查询串**原样交回给老的 `QueryParser`。
//! 只有确实出现操作符时才启用下面这套分组/过滤逻辑。

use anyhow::{Result, bail};

/// 比较符：日期和体积过滤共用同一组。
///
/// 只支持这四种；`mtime:` / `size:` 后面缺了比较符会直接报错，而不是猜一个默认
/// 语义——过滤条件写错却静默生效，比直接报错危险得多（用户会以为过滤起作用了）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cmp {
    /// `>`：严格大于。
    Gt,
    /// `>=`：大于等于。
    Ge,
    /// `<`：严格小于。
    Lt,
    /// `<=`：小于等于。
    Le,
}

/// 一条 `mtime:` 过滤，已把日期归约成"当天 00:00 的毫秒时间戳"和"次日 00:00 的
/// 毫秒时间戳"两个边界（都按 UTC，跟索引里存的 mtime 口径一致——见 indexer 的
/// `file_stat`，取的是 `SystemTime` 相对 `UNIX_EPOCH` 的毫秒数）。
///
/// 为什么按"整天"而不是"某一瞬间"来比：用户写 `mtime:>2026-01-01` 的直觉是
/// "在这一天之后修改的"，把 1 月 1 号一整天都算进去或排除掉，比纠结当天几点几分
/// 更符合预期。所以：
/// - `>D`  → mtime ≥ 次日 0 点（1 号当天不算，从 2 号起）；
/// - `>=D` → mtime ≥ 当天 0 点（含 1 号当天）；
/// - `<D`  → mtime < 当天 0 点（不含 1 号当天）；
/// - `<=D` → mtime < 次日 0 点（含 1 号一整天）。
///
/// `YYYY-MM` 只精确到月：把"当天"换成"当月 1 号 0 点"、"次日"换成"次月 1 号 0 点"，
/// 语义完全同构。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DateBound {
    /// 比较符。
    pub cmp: Cmp,
    /// 日期粒度起点（当天 / 当月 1 号）的 UTC 毫秒时间戳。
    pub start_ms: i64,
    /// 日期粒度终点（次日 / 次月 1 号）的 UTC 毫秒时间戳。
    pub next_ms: i64,
}

/// 一条 `size:` 过滤，已把 `10mb` / `500kb` 这类写法折算成字节数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SizeBound {
    /// 比较符。
    pub cmp: Cmp,
    /// 折算成字节的阈值。
    pub bytes: u64,
}

/// 一条 `path:` 过滤的操作数。
///
/// `phrase` 记录用户是否给操作数加了引号（`path:"my docs"`）：加了就按整体（相邻
/// 短语）匹配路径，没加就按分词后的词/子词各自匹配。真正建查询时用得到这个区分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathTerm {
    /// 剥掉引号后的路径关键词原文（大小写保留，交给分词器时再统一小写）。
    pub operand: String,
    /// 是否是带引号的整体匹配。
    pub phrase: bool,
}

/// 一条 `text:` / `content:` 正文限定过滤的操作数（Issue #61）。
///
/// 只在已索引正文 / 图片 OCR 文本（`content` / `content_chars`）里匹配，不把文件名
/// 算作命中；多条组合时要求每个词都真正出现在文档内容或截图文字里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextTerm {
    /// 剥掉引号后的正文关键词原文。
    pub operand: String,
    /// 是否带引号（短语 / 整体匹配）。
    pub phrase: bool,
}

/// 一个 AND 分组：`OR` 把整串切成若干组，**同一组内**的所有条件是 AND（合取）。
///
/// 这就落实了"AND 优先级高于 OR"——空格分隔的相邻条件先在组内 AND 到一起，
/// `OR` 才把组与组并起来。各类条件分桶存放，建查询时分别翻译成 tantivy 子查询
/// 再按 Must / MustNot 组合。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Group {
    /// 正内容词，**保留引号原样**：直接交给 tantivy 的 `QueryParser`，让它自己
    /// 决定是普通词还是 `"短语"`，不重复造一套短语解析。
    pub content: Vec<String>,
    /// 仅匹配正文 / OCR 文本的词（`text:` / `content:`），排除文件名误命中。
    pub texts: Vec<TextTerm>,
    /// 被排除的内容词（`-词` 或 `NOT 词`），同样保留引号原样交给 `QueryParser`，
    /// 建查询时挂到 `Occur::MustNot`。
    pub excluded: Vec<String>,
    /// `path:` 路径过滤。
    pub paths: Vec<PathTerm>,
    /// `mtime:` 时间过滤。
    pub mtimes: Vec<DateBound>,
    /// `size:` 体积过滤。
    pub sizes: Vec<SizeBound>,
}

impl Group {
    /// 组里一条有效条件都没有（可能是 `OR OR` 之间的空段）——这种空组要丢掉，
    /// 不能让它变成一个"匹配任意文档"的空 BooleanQuery 把结果放宽。
    fn is_empty(&self) -> bool {
        self.content.is_empty()
            && self.texts.is_empty()
            && self.excluded.is_empty()
            && self.paths.is_empty()
            && self.mtimes.is_empty()
            && self.sizes.is_empty()
    }
}

/// 一次查询串解析的结果。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// 整串里到底有没有出现操作符。false 时 `groups` 一定为空，调用方应当忽略它、
    /// 走老的"整串原样交给 QueryParser"路径，保证无操作符查询逐字节向后兼容。
    pub has_operators: bool,
    /// OR 分隔出来的各个 AND 组（已剔掉空组）。仅在 `has_operators` 为 true 时有意义。
    pub groups: Vec<Group>,
}

fn is_tag_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | '，')
}

/// 将引号外的逗号（`,` / `，`）归一化为空格，使 `"dog", "cat"`、`"dog","cat"`、
/// `dog, cat`、`猫，狗` 都能作为多标签 AND 查询正常解析；双引号内部（如 `"hello, world"`）
/// 原样保留（Issue #61）。
pub(crate) fn normalize_tag_separators(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut in_quote = false;
    for ch in query.chars() {
        if ch == '"' {
            in_quote = !in_quote;
            out.push(ch);
        } else if !in_quote && matches!(ch, ',' | '，') {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// 把查询串切成保留引号的顶层 token：空白与引号外逗号（`,` / `，`）作分隔符，
/// 但一对双引号会把中间的空白和逗号保护起来成为同一个 token（引号本身一并保留，
/// 好让上层区分"带引号的整体"和普通词）。
///
/// 这样 `path:"my docs"` 会整体成一个 token（引号在 `path:` 之后才打开，中间空格
/// 被保护），`"dog", "cat"` 会拆成 `["\"dog\"", "\"cat\""]`。
fn tokenize(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut has = false;
    for ch in query.chars() {
        if ch == '"' {
            in_quote = !in_quote;
            cur.push(ch);
            has = true;
        } else if is_tag_separator(ch) && !in_quote {
            if has {
                out.push(std::mem::take(&mut cur));
                has = false;
            }
        } else {
            cur.push(ch);
            has = true;
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// 把 `字段:剩余` 的 token 拆成（小写字段名, 剩余）。只有冒号前是非空、纯 ASCII
/// 字母时才认作字段前缀——否则像 `12:30`、`http://x` 这种含冒号的普通词会被误判
/// 成字段查询。字段名统一小写，好让 `PATH:`、`Path:` 也能被识别。
fn split_field(token: &str) -> Option<(String, &str)> {
    let colon = token.find(':')?;
    let field = &token[..colon];
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some((field.to_ascii_lowercase(), &token[colon + 1..]))
}

/// 判定一个以 `-` 开头的词项是否为排除操作符，若是则返回剥去前导 `-` 后的被排除内容。
///
/// 豁免两类常见代码/命令行字面量，不误判为反选排除：
/// - 单独 `-` 或 CLI 双连字符参数（如 `--goto`、`--no-bundle`、`---`）；
/// - 负数字面量（`-` 后紧跟 ASCII 数字或 `.数字`，如 `-1`、`-42.5`、`-.5`）。
pub(crate) fn as_dash_exclusion(token: &str) -> Option<&str> {
    let rest = token.strip_prefix('-')?;
    if rest.is_empty() || rest.starts_with('-') {
        return None;
    }
    let bytes = rest.as_bytes();
    if bytes[0].is_ascii_digit()
        || (bytes[0] == b'.' && bytes.get(1).is_some_and(u8::is_ascii_digit))
    {
        return None;
    }
    Some(rest)
}

/// 判断紧跟在大写 `NOT` 后面的词项是否属于 SQL / 代码固定搭配（如 `NOT NULL`、`NOT EXISTS`），
/// 避免搜 `CREATE TABLE users NOT NULL` 时把包含 `NULL` 的文档反选排除。
pub(crate) fn is_sql_not_follower(next_token: &str) -> bool {
    let cleaned = next_token.trim_matches(|c: char| matches!(c, '(' | ')' | ';' | ','));
    matches!(cleaned.to_ascii_uppercase().as_str(), "NULL" | "EXISTS")
}

/// 判断整串 token 序列里是否确实包含需要启用结构化解析的操作符。
///
/// 注意大小写规则：`OR` / `NOT` **只有大写**才算操作符，小写 `or` / `not` 当普通词；
/// 但 `NOT NULL` / `NOT EXISTS` 豁免为普通内容词；`--flag` 与 `-1` 负数同样不算排除操作符。
fn has_any_operator(tokens: &[String]) -> bool {
    for (idx, token) in tokens.iter().enumerate() {
        if token == "OR" {
            return true;
        }
        if token == "NOT" {
            if tokens
                .get(idx + 1)
                .is_some_and(|next| is_sql_not_follower(next))
            {
                continue;
            }
            return true;
        }
        if as_dash_exclusion(token).is_some() {
            return true;
        }
        if matches!(
            split_field(token),
            Some((ref f, _))
                if f == "path" || f == "mtime" || f == "size" || f == "text" || f == "content"
        ) {
            return true;
        }
    }
    false
}

/// 剥掉操作数两端配对的双引号，返回（内层文本, 是否原本带引号）。
fn unquote(s: &str) -> (String, bool) {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        (s[1..s.len() - 1].to_string(), true)
    } else {
        (s.to_string(), false)
    }
}

/// 解析查询串里的内联操作符。无操作符时返回 `has_operators: false`，让调用方走老路径。
pub(crate) fn parse(query: &str) -> Result<Parsed> {
    let tokens = tokenize(query);
    if !has_any_operator(&tokens) {
        // 没有任何操作符：不做结构化拆分，交回调用方按老逻辑整串解析，保证向后兼容。
        return Ok(Parsed {
            has_operators: false,
            groups: Vec::new(),
        });
    }

    // 先按大写 OR 把 token 流切成一组组；组内再逐个 token 分类。
    let mut groups_tokens: Vec<Vec<&str>> = vec![Vec::new()];
    for tok in &tokens {
        if tok == "OR" {
            groups_tokens.push(Vec::new());
        } else {
            groups_tokens
                .last_mut()
                .expect("至少有一组")
                .push(tok.as_str());
        }
    }

    let mut groups = Vec::new();
    for gt in groups_tokens {
        let group = classify_group(&gt)?;
        // 空组（例如首尾多余的 OR、或 `OR OR` 之间）直接丢弃，不放宽结果。
        if !group.is_empty() {
            groups.push(group);
        }
    }
    if groups.is_empty() {
        bail!(crate::i18n::tr_str(
            "查询里只有 OR / NOT 之类的连接词，没有实际的检索条件"
        ));
    }

    Ok(Parsed {
        has_operators: true,
        groups,
    })
}

/// 把一组（OR 之间的一段）token 分类进 [`Group`] 的各个桶。非法操作数（如
/// `mtime:>abc`）在这里就地报清晰中文错误，不会被静默当成普通词——静默会让用户
/// 误以为过滤生效了。
fn classify_group(tokens: &[&str]) -> Result<Group> {
    let mut g = Group::default();
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        i += 1;

        // NOT 词：吃掉后面一个 token 作为排除项（保留引号交给上层处理短语）；
        // 若后面紧跟 SQL `NULL` / `EXISTS`（如 `NOT NULL`），豁免为正向普通内容词。
        if tok == "NOT" {
            match tokens.get(i) {
                Some(next) if is_sql_not_follower(next) => {
                    g.content.push(tok.to_string());
                }
                Some(next) => {
                    g.excluded.push((*next).to_string());
                    i += 1;
                }
                None => bail!(crate::i18n::tr_str(
                    "NOT 后面缺少要排除的词，例如 `限流 NOT 废弃`"
                )),
            }
            continue;
        }

        // -词：前导减号排除（排除单独 `-`、`--flag` 双连字符参数与 `-1` 负数）。
        if let Some(rest) = as_dash_exclusion(tok) {
            g.excluded.push(rest.to_string());
            continue;
        }

        // 已知字段前缀。当同组包含其它词项且冒号右侧为空（即代码字面量 `size: u64`、
        // `mtime: i64`、`path: &Path`、`text: &str`、`content: String`）时，剥掉冒号当作普通词；
        // 孤立无参的 `path:` / `text:` 或显式非法参数（如 `size:>10xyz`、`path:""`）继续报错。
        if let Some((field, rest)) = split_field(tok) {
            match field.as_str() {
                "path" => {
                    if rest.is_empty() && tokens.len() >= 2 {
                        g.content.push(field);
                        continue;
                    }
                    let (operand, phrase) = unquote(rest);
                    if operand.trim().is_empty() {
                        bail!(crate::i18n::tr_str(
                            "path: 后面要跟路径关键词，例如 `path:报告` 或 `path:\"我的 文档\"`"
                        ));
                    }
                    g.paths.push(PathTerm { operand, phrase });
                    continue;
                }
                "text" | "content" => {
                    if rest.is_empty() && tokens.len() >= 2 {
                        g.content.push(field);
                        continue;
                    }
                    let (operand, phrase) = unquote(rest);
                    if operand.trim().is_empty() {
                        bail!(tr!(
                            "{field}: 后面要跟正文关键词，例如 `text:dog` 或 `text:\"dark mode\"`"
                        ));
                    }
                    g.texts.push(TextTerm { operand, phrase });
                    continue;
                }
                "mtime" => {
                    if rest.is_empty() && tokens.len() >= 2 {
                        g.content.push(field);
                        continue;
                    }
                    g.mtimes.push(parse_date_bound(rest)?);
                    continue;
                }
                "size" => {
                    if rest.is_empty() && tokens.len() >= 2 {
                        g.content.push(field);
                        continue;
                    }
                    g.sizes.push(parse_size_bound(rest)?);
                    continue;
                }
                _ => {}
            }
        }

        // 普通内容词（含 `"短语"`）：原样保留，交给 tantivy 的 QueryParser。
        g.content.push(tok.to_string());
    }
    Ok(g)
}

/// 从 `>=2026-01-01` 这类操作数里切出比较符和后面的实体，比较符缺失直接报错。
/// 注意 `>=` / `<=` 要在 `>` / `<` 之前判，否则会把两字符符号错切成单字符。
fn split_cmp(operand: &str) -> Result<(Cmp, &str)> {
    if let Some(rest) = operand.strip_prefix(">=") {
        Ok((Cmp::Ge, rest))
    } else if let Some(rest) = operand.strip_prefix("<=") {
        Ok((Cmp::Le, rest))
    } else if let Some(rest) = operand.strip_prefix('>') {
        Ok((Cmp::Gt, rest))
    } else if let Some(rest) = operand.strip_prefix('<') {
        Ok((Cmp::Lt, rest))
    } else {
        bail!(tr!(
            "过滤条件 \"{operand}\" 缺少比较符，要写成 >、>=、< 或 <=，例如 mtime:>2026-01-01 或 size:<500kb"
        ))
    }
}

/// 解析 `mtime:` 操作数，支持 `YYYY-MM-DD` 和 `YYYY-MM` 两种日期粒度。
fn parse_date_bound(operand: &str) -> Result<DateBound> {
    let (cmp, date_str) = split_cmp(operand)?;
    let parts: Vec<&str> = date_str.split('-').collect();
    let bad = || tr!("日期 \"{date_str}\" 格式不对，要写成 YYYY-MM-DD 或 YYYY-MM");

    let parse_num =
        |s: &str| -> Result<i64> { s.parse::<i64>().map_err(|_| anyhow::anyhow!(bad())) };

    let (year, month, day, has_day) = match parts.as_slice() {
        [y, m, d] => (parse_num(y)?, parse_num(m)?, parse_num(d)?, true),
        [y, m] => (parse_num(y)?, parse_num(m)?, 1, false),
        _ => bail!(bad()),
    };
    if !(1..=9999).contains(&year) {
        bail!(tr!("日期 \"{date_str}\" 的年份要在 1..=9999 之间"));
    }
    if !(1..=12).contains(&month) {
        bail!(tr!("日期 \"{date_str}\" 的月份要在 1..=12 之间"));
    }
    let dim = days_in_month(year, month as u32);
    if has_day && !(1..=dim as i64).contains(&day) {
        bail!(tr!("日期 \"{date_str}\" 的日要在 1..={dim} 之间"));
    }

    let overflow_err = || anyhow::anyhow!(tr!("日期 \"{date_str}\" 超出有效时间戳范围"));
    let start_ms = checked_date_to_ms(year, month as u32, day as u32).ok_or_else(overflow_err)?;
    // 同一天/同一月的"下一格"起点：有日就 +1 天（UTC 下一天恒为 86_400_000 毫秒，
    // 没有夏令时/闰秒的坑），没日就跳到次月 1 号。
    let next_ms = if has_day {
        start_ms.checked_add(MS_PER_DAY).ok_or_else(overflow_err)?
    } else {
        let (ny, nm) = if month == 12 {
            (year.checked_add(1).ok_or_else(overflow_err)?, 1)
        } else {
            (year, month as u32 + 1)
        };
        checked_date_to_ms(ny, nm, 1).ok_or_else(overflow_err)?
    };
    Ok(DateBound {
        cmp,
        start_ms,
        next_ms,
    })
}

/// 解析 `size:` 操作数：数字 + 可选单位（kb/mb/gb，大小写不敏感；无单位或 b 按字节）。
fn parse_size_bound(operand: &str) -> Result<SizeBound> {
    let (cmp, rest) = split_cmp(operand)?;
    let rest = rest.trim();
    if rest.is_empty() {
        bail!(crate::i18n::tr_str(
            "size: 后面要跟体积，例如 size:>10mb 或 size:<500kb"
        ));
    }

    // 数字部分：数字和小数点连续段；剩下的当单位。允许 `1.5mb` 这种小数写法。
    let split_at = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let (num_str, unit_str) = rest.split_at(split_at);
    let num: f64 = num_str
        .parse()
        .map_err(|_| anyhow::anyhow!(tr!("体积 \"{rest}\" 里的数字部分无法解析")))?;
    if num < 0.0 {
        bail!(tr!("体积不能是负数：\"{rest}\""));
    }

    let multiplier: f64 = match unit_str.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        other => bail!(tr!(
            "不认识的体积单位 \"{other}\"，只支持 kb / mb / gb（或省略按字节）"
        )),
    };

    let bytes = (num * multiplier).round();
    // f64 乘出来可能超出 u64（比如 `size:>99999999gb`）；夹到 u64::MAX 而不是溢出 panic。
    let bytes = if bytes >= u64::MAX as f64 {
        u64::MAX
    } else {
        bytes as u64
    };
    Ok(SizeBound { cmp, bytes })
}

/// 一天的毫秒数（UTC，无夏令时/闰秒）。
const MS_PER_DAY: i64 = 86_400_000;

/// 某年某月的天数（处理闰年二月）。
fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// 公历闰年判定。
fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 把公历 (年,月,日) 折算成 UTC 0 点相对 1970-01-01 的毫秒时间戳，跟索引里 mtime
/// 的口径一致。用 Howard Hinnant 的 days_from_civil 算法直接算"距纪元的天数"，
/// 不引入 chrono/time 依赖——只做日期到时间戳的定点换算，一个纯算术函数足够，
/// 没必要为此多背一个日期库。
fn checked_date_to_ms(year: i64, month: u32, day: u32) -> Option<i64> {
    let m = month as i64;
    let d = day as i64;
    // 把 1、2 月算作上一年的 13、14 月，好让 2 月的闰日落在"年末"，公式更规整。
    let y = if m <= 2 { year.checked_sub(1)? } else { year };
    let era = (if y >= 0 { y } else { y.checked_sub(399)? }) / 400;
    let yoe = y.checked_sub(era.checked_mul(400)?)?; // [0, 399]
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe
        .checked_mul(365)?
        .checked_add(yoe / 4)?
        .checked_sub(yoe / 100)?
        .checked_add(doy)?; // [0, 146096]
    let days = era
        .checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)?; // 距 1970-01-01 的天数
    days.checked_mul(MS_PER_DAY)
}

#[cfg(test)]
fn date_to_ms(year: i64, month: u32, day: u32) -> i64 {
    checked_date_to_ms(year, month, day).expect("valid test date")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_operator_query_signals_passthrough() {
        // 纯词、短语、ext: 都不算我们的操作符 → has_operators=false，走老路径。
        for q in ["限流 中间件", "\"unique marker\"", "分布式", "ext:md 限流"] {
            let parsed = parse(q).unwrap();
            assert!(!parsed.has_operators, "查询 {q:?} 不该被判成含操作符");
            assert!(parsed.groups.is_empty());
        }
    }

    #[test]
    fn lowercase_or_and_not_are_plain_words() {
        // 小写 or/not 是普通英文词，不当连接/排除操作符。
        let parsed = parse("cats or dogs").unwrap();
        assert!(!parsed.has_operators);
        let parsed = parse("shall not pass").unwrap();
        assert!(!parsed.has_operators);
    }

    #[test]
    fn date_to_ms_epoch_and_known_dates() {
        assert_eq!(date_to_ms(1970, 1, 1), 0);
        assert_eq!(date_to_ms(1970, 1, 2), MS_PER_DAY);
        // 2000-01-01 距纪元 10957 天（含 8 个闰年：72,76,...,96 共 8 个 + 无 1900）。
        assert_eq!(date_to_ms(2000, 1, 1), 10957 * MS_PER_DAY);
    }

    #[test]
    fn parse_mtime_day_bounds() {
        let b = parse_date_bound(">2026-01-01").unwrap();
        assert_eq!(b.cmp, Cmp::Gt);
        assert_eq!(b.start_ms, date_to_ms(2026, 1, 1));
        assert_eq!(b.next_ms, date_to_ms(2026, 1, 2));

        let b = parse_date_bound(">=2026-07").unwrap();
        assert_eq!(b.cmp, Cmp::Ge);
        assert_eq!(b.start_ms, date_to_ms(2026, 7, 1));
        // YYYY-MM 的 next 是次月 1 号。
        assert_eq!(b.next_ms, date_to_ms(2026, 8, 1));

        // 12 月的次月要跨年。
        let b = parse_date_bound("<2026-12").unwrap();
        assert_eq!(b.next_ms, date_to_ms(2027, 1, 1));
    }

    #[test]
    fn parse_mtime_rejects_garbage() {
        assert!(parse_date_bound(">abc").is_err());
        assert!(parse_date_bound(">2026-13-01").is_err(), "月份越界应报错");
        assert!(parse_date_bound(">2026-02-30").is_err(), "2 月没有 30 号");
        assert!(parse_date_bound("2026-01-01").is_err(), "缺比较符应报错");
    }

    #[test]
    fn parse_size_units_case_insensitive() {
        assert_eq!(parse_size_bound(">10mb").unwrap().bytes, 10 * 1024 * 1024);
        assert_eq!(parse_size_bound("<500KB").unwrap().bytes, 500 * 1024);
        assert_eq!(parse_size_bound(">=1Gb").unwrap().bytes, 1024 * 1024 * 1024);
        // 无单位按字节。
        assert_eq!(parse_size_bound(">1024").unwrap().bytes, 1024);
        // 小数写法。
        assert_eq!(
            parse_size_bound(">1.5mb").unwrap().bytes,
            (1.5 * 1024.0 * 1024.0) as u64
        );
    }

    #[test]
    fn parse_size_rejects_garbage() {
        assert!(parse_size_bound(">abc").is_err());
        assert!(parse_size_bound(">10tb").is_err(), "不支持的单位应报错");
        assert!(parse_size_bound("10mb").is_err(), "缺比较符应报错");
    }

    #[test]
    fn or_splits_into_groups_and_space_is_and_within_group() {
        let parsed = parse("限流 中间件 OR 熔断").unwrap();
        assert!(parsed.has_operators);
        assert_eq!(parsed.groups.len(), 2, "OR 应切成两组");
        assert_eq!(parsed.groups[0].content, vec!["限流", "中间件"]);
        assert_eq!(parsed.groups[1].content, vec!["熔断"]);
    }

    #[test]
    fn exclusion_via_dash_and_not() {
        let parsed = parse("限流 -废弃").unwrap();
        assert_eq!(parsed.groups[0].content, vec!["限流"]);
        assert_eq!(parsed.groups[0].excluded, vec!["废弃"]);

        let parsed = parse("限流 NOT 废弃").unwrap();
        assert_eq!(parsed.groups[0].content, vec!["限流"]);
        assert_eq!(parsed.groups[0].excluded, vec!["废弃"]);
    }

    #[test]
    fn path_operand_quoted_vs_bare() {
        let parsed = parse("path:报告").unwrap();
        assert_eq!(
            parsed.groups[0].paths,
            vec![PathTerm {
                operand: "报告".to_string(),
                phrase: false
            }]
        );

        let parsed = parse("path:\"my docs\"").unwrap();
        assert_eq!(
            parsed.groups[0].paths,
            vec![PathTerm {
                operand: "my docs".to_string(),
                phrase: true
            }]
        );
    }

    #[test]
    fn combined_operators_in_one_group() {
        let parsed = parse("限流 path:src mtime:>2026-01-01 size:<1mb -草稿").unwrap();
        let g = &parsed.groups[0];
        assert_eq!(g.content, vec!["限流"]);
        assert_eq!(g.excluded, vec!["草稿"]);
        assert_eq!(g.paths.len(), 1);
        assert_eq!(g.mtimes.len(), 1);
        assert_eq!(g.sizes.len(), 1);
    }

    #[test]
    fn ext_prefix_stays_content_for_backward_compat() {
        // ext: 不是我们接管的字段，但和别的操作符同现时要原样留在内容词里，
        // 交给 tantivy QueryParser（它本就支持 ext:md）。
        let parsed = parse("ext:md -草稿").unwrap();
        assert!(parsed.has_operators);
        assert_eq!(parsed.groups[0].content, vec!["ext:md"]);
        assert_eq!(parsed.groups[0].excluded, vec!["草稿"]);
    }

    #[test]
    fn empty_operand_errors() {
        assert!(parse("path:").is_err(), "path: 空操作数应报错");
        assert!(parse("path:\"\"").is_err(), "path 引号里为空应报错");
        assert!(parse("text:").is_err(), "text: 空操作数应报错");
        assert!(parse("content:\"\"").is_err(), "content 引号里为空应报错");
    }

    #[test]
    fn comma_separated_tags_and_text_operator() {
        assert_eq!(
            normalize_tag_separators("\"dog\", \"cat\""),
            "\"dog\"  \"cat\""
        );
        assert_eq!(
            normalize_tag_separators("\"dog\",\"cat\""),
            "\"dog\" \"cat\""
        );
        assert_eq!(normalize_tag_separators("\"猫\"，\"狗\""), "\"猫\" \"狗\"");
        assert_eq!(
            normalize_tag_separators("\"hello, world\", tag"),
            "\"hello, world\"  tag"
        );

        let parsed = parse("text:dog, text:\"dark mode\", content:cat").unwrap();
        assert!(parsed.has_operators);
        assert_eq!(parsed.groups.len(), 1);
        assert_eq!(
            parsed.groups[0].texts,
            vec![
                TextTerm {
                    operand: "dog".to_string(),
                    phrase: false
                },
                TextTerm {
                    operand: "dark mode".to_string(),
                    phrase: true
                },
                TextTerm {
                    operand: "cat".to_string(),
                    phrase: false
                },
            ]
        );
    }

    #[test]
    fn only_connectives_errors() {
        // 只有 NOT 缺被排除词、或只有 OR，都不是有效查询。
        assert!(parse("NOT").is_err());
    }

    #[test]
    fn colon_space_code_literals_cli_flags_negative_numbers_sql_not_null_and_year_overflow() {
        for (q, expected_words) in [
            ("size: u64", vec!["size", "u64"]),
            ("mtime: i64", vec!["mtime", "i64"]),
            ("path: &Path", vec!["path", "&Path"]),
            ("text: &str", vec!["text", "&str"]),
            ("content: String", vec!["content", "String"]),
        ] {
            let parsed = parse(q).unwrap();
            assert!(parsed.has_operators);
            assert_eq!(parsed.groups.len(), 1);
            assert_eq!(parsed.groups[0].content, expected_words, "query={q}");
        }

        // CLI 双连字符、负数字面量、SQL NOT NULL / NOT EXISTS 不应误识别为反选排除
        for plain in [
            "code --goto",
            "build --no-bundle",
            "return -1",
            "delta -42.5",
            "CREATE TABLE users NOT NULL",
            "CREATE TABLE IF NOT EXISTS users",
            "col NOT null",
        ] {
            let parsed = parse(plain).unwrap();
            assert!(
                !parsed.has_operators,
                "查询 {plain:?} 不应被误判为排除操作符"
            );
        }

        // 与其它操作符同组时，--goto / -1 / NOT NULL 同样进入正向 content 而非 excluded
        let mixed = parse("CREATE TABLE users NOT NULL --strict -1 -废弃").unwrap();
        assert!(mixed.has_operators);
        assert_eq!(
            mixed.groups[0].content,
            vec!["CREATE", "TABLE", "users", "NOT", "NULL", "--strict", "-1"]
        );
        assert_eq!(mixed.groups[0].excluded, vec!["废弃"]);

        // 显式非法参数与极端年份溢出均安全返回 Err，绝不 panic
        assert!(parse("size:>10xyz").is_err());
        assert!(parse_date_bound(">300000000-01-01").is_err());
        assert!(parse_date_bound(">9223372036854775807-12").is_err());
        assert!(parse_date_bound("<0000-01-01").is_err());
        assert!(parse_date_bound(">10000-01-01").is_err());
    }
}
