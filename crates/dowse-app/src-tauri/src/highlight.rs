use std::ops::Range;

use serde::Serialize;

/// 前端渲染高亮的最小单元：一段文本 + 是否命中。
///
/// 设计上刻意不把"字节区间 + 原文"这套契约透传给前端——tantivy 的区间是
/// UTF-8 字节偏移，JS 字符串是 UTF-16，两边偏移换算是个坑（尤其中文超出
/// BMP 或者带 emoji 时更容易错）。这里在 Rust 侧就把文本切好段落，前端
/// 只管按顺序渲染，不用碰任何偏移量。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TextSegment {
    pub text: String,
    pub highlighted: bool,
}

/// 把已排序且互不重叠的字节区间切成 TextSegment 序列。
///
/// 防御性设计：区间越界或没落在 UTF-8 字符边界上就跳过该区间（不 panic），
/// 因为 name 高亮的区间是本模块自己算的（不像 dowse 的 search()
/// 有严格契约保证），大小写转换在极少数 Unicode 场景下可能导致字节长度
/// 变化，宁可漏高亮也不能让浮窗直接崩溃。
pub fn segments_from_ranges(text: &str, ranges: &[Range<usize>]) -> Vec<TextSegment> {
    let mut segments = Vec::with_capacity(ranges.len() * 2 + 1);
    let mut cursor = 0usize;

    for r in ranges {
        if r.start > r.end || r.end > text.len() || r.start < cursor {
            continue;
        }
        if !text.is_char_boundary(r.start) || !text.is_char_boundary(r.end) {
            continue;
        }
        if r.start > cursor {
            segments.push(TextSegment {
                text: text[cursor..r.start].to_string(),
                highlighted: false,
            });
        }
        if r.end > r.start {
            segments.push(TextSegment {
                text: text[r.start..r.end].to_string(),
                highlighted: true,
            });
        }
        cursor = r.end;
    }
    if cursor < text.len() {
        segments.push(TextSegment {
            text: text[cursor..].to_string(),
            highlighted: false,
        });
    }
    if segments.is_empty() {
        segments.push(TextSegment {
            text: text.to_string(),
            highlighted: false,
        });
    }
    segments
}

/// 引号感知的顶层查询切词：引号外的空白与逗号（`,` / `，`）作为分隔符，
/// 成对双引号内部的空格和逗号保持在同一个 token 内（例如 `text:"dark mode"`、`-"draft v2"`）。
fn tokenize_query_quote_aware(query_str: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut has = false;
    for ch in query_str.chars() {
        if ch == '"' {
            in_quote = !in_quote;
            cur.push(ch);
            has = true;
        } else if !in_quote && (ch.is_whitespace() || matches!(ch, ',' | '，')) {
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

fn is_dash_exclusion_token(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('-') {
        return false;
    }
    let bytes = rest.as_bytes();
    !(bytes[0].is_ascii_digit()
        || (bytes[0] == b'.' && bytes.get(1).is_some_and(u8::is_ascii_digit)))
}

fn is_sql_not_follower(next_token: &str) -> bool {
    let cleaned = next_token.trim_matches(|c: char| matches!(c, '(' | ')' | ';' | ',' | '"'));
    matches!(cleaned.to_ascii_uppercase().as_str(), "NULL" | "EXISTS")
}

fn is_non_name_field_operator(token: &str) -> bool {
    let Some((field, _)) = token.split_once(':') else {
        return false;
    };
    !field.is_empty()
        && field.bytes().all(|b| b.is_ascii_alphabetic())
        && matches!(
            field.to_ascii_lowercase().as_str(),
            "text" | "content" | "mtime" | "size" | "path" | "ext"
        )
}

fn extract_highlight_terms(query_str: &str) -> Vec<String> {
    let tokens = tokenize_query_quote_aware(query_str);
    let mut terms = Vec::with_capacity(tokens.len());
    let mut idx = 0usize;
    while idx < tokens.len() {
        let raw = tokens[idx].trim();
        idx += 1;
        if raw.is_empty() || raw == "OR" {
            continue;
        }
        if raw == "NOT" {
            if let Some(next) = tokens.get(idx)
                && !is_sql_not_follower(next)
            {
                idx += 1;
            }
            continue;
        }
        if is_dash_exclusion_token(raw) || is_non_name_field_operator(raw) {
            continue;
        }
        let cleaned = dowse::fold_for_search(raw.trim_matches('"').trim());
        if !cleaned.is_empty() {
            terms.push(cleaned);
        }
    }
    terms
}

struct LowercaseMapping {
    lower: String,
    /// `lower` 中每个 UTF-8 字节对应的原串字符起始字节偏移。
    byte_to_orig_start: Vec<usize>,
    /// `lower` 中每个 UTF-8 字节对应的原串字符结束字节偏移。
    byte_to_orig_end: Vec<usize>,
    /// 该 `lower` 字节是否恰为某个原串字符展开后的首字节（防止从 `œ → oe` 展开的中间起始命中）。
    is_orig_char_start: Vec<bool>,
}

impl LowercaseMapping {
    fn build(text: &str) -> Self {
        let mut lower = String::with_capacity(text.len());
        let mut byte_to_orig_start = Vec::with_capacity(text.len());
        let mut byte_to_orig_end = Vec::with_capacity(text.len());
        let mut is_orig_char_start = Vec::with_capacity(text.len());

        for (orig_start, ch) in text.char_indices() {
            let orig_end = orig_start + ch.len_utf8();
            let lower_start = lower.len();
            dowse::push_folded(ch, &mut lower);
            let added = lower.len() - lower_start;
            if added == 0 {
                // NFD 变音符号不产出字符：并入前一个原串字符的区间，避免高亮把字形切开。
                if let Some(&prev_end) = byte_to_orig_end.last() {
                    for end in byte_to_orig_end.iter_mut().rev() {
                        if *end != prev_end {
                            break;
                        }
                        *end = orig_end;
                    }
                }
            }
            for offset in 0..added {
                byte_to_orig_start.push(orig_start);
                byte_to_orig_end.push(orig_end);
                is_orig_char_start.push(offset == 0);
            }
        }

        Self {
            lower,
            byte_to_orig_start,
            byte_to_orig_end,
            is_orig_char_start,
        }
    }

    fn map_range(&self, lower_start: usize, lower_end: usize) -> Option<Range<usize>> {
        if lower_start >= lower_end || lower_end > self.lower.len() {
            return None;
        }
        if !self.is_orig_char_start[lower_start] {
            return None;
        }
        let orig_start = self.byte_to_orig_start[lower_start];
        let orig_end = self.byte_to_orig_end[lower_end - 1];
        (orig_start < orig_end).then_some(orig_start..orig_end)
    }
}

/// 文件名高亮：对查询词做大小写与拉丁变音符号均不敏感的子串匹配（精确维护折叠前后的字节映射）。
pub fn highlight_name(name: &str, query_str: &str) -> Vec<TextSegment> {
    let terms = extract_highlight_terms(query_str);
    if terms.is_empty() {
        return vec![TextSegment {
            text: name.to_string(),
            highlighted: false,
        }];
    }

    let mapped = LowercaseMapping::build(name);
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for term in &terms {
        if term.is_empty() {
            continue;
        }
        let before_len = ranges.len();
        let mut cursor = 0usize;
        while cursor < mapped.lower.len() {
            let Some(pos) = mapped.lower[cursor..].find(term.as_str()) else {
                break;
            };
            let start = cursor + pos;
            let end = start + term.len();
            if let Some(orig_range) = mapped.map_range(start, end) {
                ranges.push(orig_range);
                cursor = end;
            } else {
                let step = mapped.lower[start..]
                    .chars()
                    .next()
                    .map_or(1, char::len_utf8);
                cursor = start + step;
            }
        }
        // 字面优先：仅当纯 ASCII 字母查询词未命中字面字符时，回退检查文件名汉字拼音区间。
        if ranges.len() == before_len && term.bytes().all(|b| b.is_ascii_alphabetic()) {
            ranges.extend(dowse::pinyin_match_char_ranges(name, term));
        }
    }

    if ranges.is_empty() {
        return vec![TextSegment {
            text: name.to_string(),
            highlighted: false,
        }];
    }

    segments_from_ranges(name, &dowse::normalize_ranges(ranges))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_name_ignores_accents_in_both_directions() {
        let hit = |name: &str, query: &str| -> Vec<String> {
            highlight_name(name, query)
                .into_iter()
                .filter(|s| s.highlighted)
                .map(|s| s.text)
                .collect()
        };
        assert_eq!(hit("Résumé été.pdf", "resume"), ["Résumé"]);
        assert_eq!(hit("resume.pdf", "RÉSUMÉ"), ["resume"]);
        assert_eq!(hit("cœur.txt", "coeur"), ["cœur"]);
        assert_eq!(
            hit("re\u{301}sume\u{301}.pdf", "résumé"),
            ["re\u{301}sume\u{301}"]
        );
    }

    #[test]
    fn segments_from_ranges_no_highlight() {
        let segs = segments_from_ranges("hello", &[]);
        assert_eq!(
            segs,
            vec![TextSegment {
                text: "hello".into(),
                highlighted: false
            }]
        );
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn segments_from_ranges_middle_highlight() {
        // 每个汉字 3 字节，"对比" 是第 12..18 字节
        let segs = segments_from_ranges("限流方案对比", &[12..18]);
        assert_eq!(
            segs,
            vec![
                TextSegment {
                    text: "限流方案".into(),
                    highlighted: false
                },
                TextSegment {
                    text: "对比".into(),
                    highlighted: true
                },
            ]
        );
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn segments_from_ranges_skips_invalid_range_instead_of_panicking() {
        // 越界区间应该被跳过，而不是让 &text[start..end] panic
        let segs = segments_from_ranges("abc", &[10..20]);
        assert_eq!(
            segs,
            vec![TextSegment {
                text: "abc".into(),
                highlighted: false
            }]
        );
    }

    #[test]
    fn highlight_name_case_insensitive_ascii() {
        let segs = highlight_name("Rate-Limiter.rs", "limiter");
        assert!(
            segs.iter()
                .any(|s| s.highlighted && s.text.eq_ignore_ascii_case("Limiter"))
        );
    }

    #[test]
    fn highlight_name_multi_term_and_chinese() {
        let segs = highlight_name("限流方案对比.md", "限流 对比");
        let highlighted: Vec<&str> = segs
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(highlighted, vec!["限流", "对比"]);
    }

    #[test]
    fn highlight_name_no_match_returns_single_plain_segment() {
        let segs = highlight_name("readme.txt", "限流");
        assert_eq!(
            segs,
            vec![TextSegment {
                text: "readme.txt".into(),
                highlighted: false
            }]
        );
    }

    #[test]
    fn highlight_name_handles_comma_tags_and_skips_text_operator() {
        let segs = highlight_name("dog_and_cat.png", "\"dog\", \"cat\"");
        assert!(segs.iter().any(|s| s.text == "dog" && s.highlighted));
        assert!(segs.iter().any(|s| s.text == "cat" && s.highlighted));

        let body_only = highlight_name("dog_and_cat.png", "text:dog, content:cat");
        assert!(body_only.iter().all(|s| !s.highlighted));
    }

    #[test]
    fn highlight_name_skips_quoted_operators_and_exclusions_without_tail_leak() {
        // RED-SRCH-07: 带空格的引号操作符与排除短语绝不能把后半截词泄漏到文件名高亮。
        let segs = highlight_name(
            "dark_mode_draft_v2_docs.md",
            r#"text:"dark mode" -"draft v2" path:"my docs" NOT "mode""#,
        );
        assert!(
            segs.iter().all(|s| !s.highlighted),
            "quoted operator/exclusion tails leaked into highlight: {segs:?}"
        );

        let mixed = highlight_name(
            "dark_mode_draft_v2_plan.md",
            r#"text:"dark mode" -"draft v2" plan"#,
        );
        let hl: Vec<&str> = mixed
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl, vec!["plan"]);
    }

    #[test]
    fn highlight_name_preserves_exact_utf8_offsets_under_unicode_case_folding() {
        // 1) 'İ' (U+0130, 2B -> "i\u{307}" 3B)
        let turkish = highlight_name("İİİ_限流方案.md", "限流");
        let hl_turkish: Vec<&str> = turkish
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_turkish, vec!["限流"]);

        let single_i_dot = highlight_name("İ_限流.md", "限流");
        let hl_single: Vec<&str> = single_i_dot
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_single, vec!["限流"]);

        // 2) 'K' (U+212A Kelvin Sign, 3B -> 'k' 1B)
        let kelvin = highlight_name("Kelvin_限流方案.md", "kelvin 限流");
        let hl_kelvin: Vec<&str> = kelvin
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_kelvin, vec!["Kelvin", "限流"]);

        // 3) 'ẞ' (U+1E9E Capital Sharp S, 3B -> "ß" 2B)
        let sharp_s = highlight_name("GROẞE_限流方案.md", "große 方案");
        let hl_sharp_s: Vec<&str> = sharp_s
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_sharp_s, vec!["GROẞE", "方案"]);
    }

    #[test]
    fn highlight_name_falls_back_to_pinyin_keeping_literal_priority() {
        let name = "2026财务报销规范_终版.docx";

        let initials = highlight_name(name, "bxgf");
        let hl_initials: Vec<&str> = initials
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_initials, vec!["报销规范"]);

        let full = highlight_name(name, "2026 baoxiao");
        let hl_full: Vec<&str> = full
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_full, vec!["2026", "报销"]);

        // 字面优先："docx" 命中扩展名字面字符，不误走拼音匹配。
        let literal = highlight_name("单据说明.docx", "docx");
        let hl_literal: Vec<&str> = literal
            .iter()
            .filter(|s| s.highlighted)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(hl_literal, vec!["docx"]);
    }
}
