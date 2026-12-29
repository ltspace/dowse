//! 文件名汉字拼音召回与高亮辅助。
//!
//! 为中文文件名提供索引期全拼前缀（`baoxiao`、`guifan`）与首字母缩写前缀（`bxgf`、`cwbxgf`）
//! 词项展开，同时供桌面端列表文件名高亮反查命中的汉字字节区间（[`pinyin_match_char_ranges`]）。
//!
//! 性能与体积边界：
//! - 仅挂在文件名辅助字段 `name_prefixes` 上，正文 `content_prefixes` 不做拼音展开，零正文索引膨胀；
//! - 每段连续汉字最多取前 [`MAX_HAN_RUN_CHARS`]（24）个字，单文件名最多处理 [`MAX_HAN_RUNS`] 段，
//!   超长病态文件名保持常数级开销；
//! - 常见文件名多音字（如 `行`、`重`、`调`、`长`、`单` 等）每段最多展开 [`MAX_READING_PATHS`]（4）条
//!   读音路径，杜绝指数级组合爆炸；
//! - 同一文件名产出的拼音词项自动去重，避免重复写入倒排链表。

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use pinyin::ToPinyin;
use unicode_script::{Script, UnicodeScript};

use crate::tokenizer::AUTOCOMPLETE_MAX_PREFIX_CHARS;

/// 单段连续汉字最多参与拼音展开的字数上限。
pub(crate) const MAX_HAN_RUN_CHARS: usize = 24;

/// 单个文件名最多处理的连续汉字段数上限。
const MAX_HAN_RUNS: usize = 16;

/// 单段连续汉字的多音字路径展开上限，防止多音字密集时组合爆炸。
const MAX_READING_PATHS: usize = 4;

/// 全拼拼接前缀的最大字符长度（不超过 `AUTOCOMPLETE_MAX_PREFIX_CHARS`）。
const PINYIN_MAX_FULL_PREFIX_CHARS: usize = if 32 < AUTOCOMPLETE_MAX_PREFIX_CHARS {
    32
} else {
    AUTOCOMPLETE_MAX_PREFIX_CHARS
};

/// 一条带原文字节跨度的文件名拼音前缀词项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinyinSpanToken {
    pub offset_from: usize,
    pub offset_to: usize,
    pub text: String,
}

#[derive(Debug)]
struct HanChar {
    byte_start: usize,
    byte_end: usize,
    readings: Vec<Cow<'static, str>>,
}

/// 常见文件名、业务术语、地名与姓氏中的高频无调多音字表。
///
/// 刻意采用精选现代常用多音字表而非直接展开全量古汉语异读库（Unihan），避免
/// `家 -> gu`、`服 -> bi`、`万 -> mo` 等生僻古音既抢占 4 条路径配额，又制造误召回与怪异高亮。
fn common_heteronyms(ch: char) -> Option<&'static [&'static str]> {
    let readings: &'static [&'static str] = match ch {
        '行' => &["xing", "hang"],
        '重' => &["zhong", "chong"],
        '调' => &["diao", "tiao"],
        '长' => &["chang", "zhang"],
        '单' => &["dan", "shan", "chan"],
        '传' => &["chuan", "zhuan"],
        '藏' => &["cang", "zang"],
        '乐' => &["le", "yue"],
        '会' => &["hui", "kuai"],
        '校' => &["xiao", "jiao"],
        '参' => &["can", "shen", "cen"],
        '差' => &["cha", "chai", "ci"],
        '率' => &["lv", "lu", "shuai"],
        '模' => &["mo", "mu"],
        '还' => &["hai", "huan"],
        '朝' => &["chao", "zhao"],
        '厦' => &["xia", "sha"],
        '便' => &["bian", "pian"],
        '省' => &["sheng", "xing"],
        '角' => &["jiao", "jue"],
        '宿' => &["su", "xiu"],
        '弹' => &["dan", "tan"],
        '卡' => &["ka", "qia"],
        '壳' => &["ke", "qiao"],
        '折' => &["zhe", "she"],
        '强' => &["qiang", "jiang"],
        '降' => &["jiang", "xiang"],
        '薄' => &["bo", "bao"],
        '给' => &["gei", "ji"],
        '系' => &["xi", "ji"],
        '属' => &["shu", "zhu"],
        '番' => &["fan", "pan"],
        '秘' => &["mi", "bi"],
        '称' => &["cheng", "chen"],
        '都' => &["dou", "du"],
        '奇' => &["qi", "ji"],
        '解' => &["jie", "xie"],
        '劲' => &["jin", "jing"],
        '露' => &["lu", "lou"],
        '落' => &["luo", "la"],
        '没' => &["mei", "mo"],
        '曝' => &["bao", "pu"],
        '圈' => &["quan", "juan"],
        '刹' => &["sha", "cha"],
        '什' => &["shen", "shi"],
        '似' => &["si", "shi"],
        '拓' => &["tuo", "ta"],
        '削' => &["xue", "xiao"],
        '血' => &["xue", "xie"],
        '扎' => &["zha", "za"],
        '粘' => &["zhan", "nian"],
        '着' => &["zhe", "zhuo", "zhao"],
        '轴' => &["zhou", "zhu"],
        '了' => &["le", "liao"],
        '屏' => &["ping", "bing"],
        '塞' => &["sai", "se"],
        '识' => &["shi", "zhi"],
        '说' => &["shuo", "shui"],
        '钥' => &["yao", "yue"],
        '栅' => &["zha", "shan"],
        '纤' => &["xian", "qian"],
        '溃' => &["kui", "hui"],
        '埋' => &["mai", "man"],
        '脉' => &["mai", "mo"],
        '蔓' => &["man", "wan"],
        '弄' => &["nong", "long"],
        '朴' => &["pu", "piao"],
        '栖' => &["qi", "xi"],
        '查' => &["cha", "zha"],
        '曾' => &["ceng", "zeng"],
        '区' => &["qu", "ou"],
        '仇' => &["chou", "qiu"],
        '贾' => &["jia", "gu"],
        '柏' => &["bai", "bo"],
        '泊' => &["bo", "po"],
        '辟' => &["pi", "bi"],
        '的' => &["de", "di"],
        '地' => &["di", "de"],
        '得' => &["de", "dei"],
        '和' => &["he", "huo"],
        '核' => &["he", "hu"],
        '吓' => &["xia", "he"],
        '稽' => &["ji", "qi"],
        '召' => &["zhao", "shao"],
        _ => return None,
    };
    Some(readings)
}

/// 把单个汉字转成一组纯小写 ASCII 拼音音节（保证每项非空且仅含 `a..=z`）。
fn char_syllables(ch: char) -> Vec<Cow<'static, str>> {
    if let Some(heteronyms) = common_heteronyms(ch) {
        return heteronyms.iter().copied().map(Cow::Borrowed).collect();
    }
    let Some(py) = ch.to_pinyin() else {
        return Vec::new();
    };
    let raw = py.plain();
    if raw.is_empty() {
        return Vec::new();
    }
    if raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return vec![Cow::Borrowed(raw)];
    }

    // 处理含 `ü`（如 `绿 -> lü`、`女 -> nü`、`略 -> lüe`）或 `ê` 的音节：
    // 同时提供键盘最常用的 `v` 拼法与去点 `u` 拼法，确保纯 ASCII 输入均可命中。
    if raw.contains('ü') {
        let v_form = sanitize_ascii(&raw.replace('ü', "v"));
        let u_form = sanitize_ascii(&raw.replace('ü', "u"));
        let mut out: Vec<Cow<'static, str>> = Vec::with_capacity(2);
        if !v_form.is_empty() {
            out.push(Cow::Owned(v_form));
        }
        if !u_form.is_empty() && out.first().map(|s| s.as_ref()) != Some(u_form.as_str()) {
            out.push(Cow::Owned(u_form));
        }
        return out;
    }

    let cleaned = sanitize_ascii(&raw.replace('ê', "e"));
    if cleaned.is_empty() {
        Vec::new()
    } else {
        vec![Cow::Owned(cleaned)]
    }
}

fn sanitize_ascii(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_han(ch: char) -> bool {
    ch.script() == Script::Han
}

/// 从文件名中提取连续汉字段，每段最多取 [`MAX_HAN_RUN_CHARS`] 个汉字，总段数不超过 [`MAX_HAN_RUNS`]。
/// 若段内遇到无拼音数据的极生僻扩展汉字，在该字处自然断开，确保段内相邻音节对应原文真实相邻汉字。
fn extract_han_runs(name: &str) -> Vec<Vec<HanChar>> {
    let mut runs: Vec<Vec<HanChar>> = Vec::new();
    let mut current: Vec<HanChar> = Vec::new();
    let mut in_han_run = false;
    let mut current_han_seen = 0usize;

    let flush = |runs: &mut Vec<Vec<HanChar>>, current: &mut Vec<HanChar>| {
        if !current.is_empty() && runs.len() < MAX_HAN_RUNS {
            runs.push(std::mem::take(current));
        } else {
            current.clear();
        }
    };

    for (offset, ch) in name.char_indices() {
        if is_han(ch) {
            if !in_han_run {
                if runs.len() >= MAX_HAN_RUNS {
                    break;
                }
                in_han_run = true;
                current_han_seen = 0;
            }
            if current_han_seen >= MAX_HAN_RUN_CHARS {
                // 同一段超长连续汉字超出 24 字上限的部分跳过，直到遇到非汉字再开下一段。
                continue;
            }
            current_han_seen += 1;
            let readings = char_syllables(ch);
            if readings.is_empty() {
                flush(&mut runs, &mut current);
                if runs.len() >= MAX_HAN_RUNS {
                    break;
                }
            } else {
                current.push(HanChar {
                    byte_start: offset,
                    byte_end: offset + ch.len_utf8(),
                    readings,
                });
            }
        } else if in_han_run {
            in_han_run = false;
            current_han_seen = 0;
            flush(&mut runs, &mut current);
            if runs.len() >= MAX_HAN_RUNS {
                break;
            }
        }
    }
    flush(&mut runs, &mut current);
    runs
}

/// 将一段汉字的多音字序列展开为至多 [`MAX_READING_PATHS`] 条读音路径。
fn expand_reading_paths(run: &[HanChar]) -> Vec<Vec<&str>> {
    let mut paths: Vec<Vec<&str>> = vec![Vec::with_capacity(run.len())];
    for item in run {
        let primary = item.readings[0].as_ref();
        if item.readings.len() == 1 || paths.len() >= MAX_READING_PATHS {
            for path in &mut paths {
                path.push(primary);
            }
            continue;
        }

        let mut next: Vec<Vec<&str>> = Vec::with_capacity(MAX_READING_PATHS);
        for path in &paths {
            let mut copy = Vec::with_capacity(run.len());
            copy.extend_from_slice(path);
            copy.push(primary);
            next.push(copy);
        }
        'alts: for alt in &item.readings[1..] {
            for path in &paths {
                if next.len() >= MAX_READING_PATHS {
                    break 'alts;
                }
                let mut copy = Vec::with_capacity(run.len());
                copy.extend_from_slice(path);
                copy.push(alt.as_ref());
                next.push(copy);
            }
        }
        paths = next;
    }
    paths
}

/// 为文件名提取去重后的拼音前缀词项（含任意汉字起点开始的连续首字母前缀与全拼拼接前缀）。
///
/// 按每个汉字起始偏移 `start` 独立对后段 `&run[start..]` 展开至多 [`MAX_READING_PATHS`] 条多音字路径，
/// 避免前序多音字（如“长途调度”中的 `长`、`调`）耗尽路径预算导致后段多音字（如“银行”的 `yinhang` / `yhdzd`）漏产出。
pub(crate) fn filename_pinyin_tokens(name: &str) -> Vec<PinyinSpanToken> {
    let runs = extract_han_runs(name);
    if runs.is_empty() {
        return Vec::new();
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<PinyinSpanToken> = Vec::new();

    for run in &runs {
        let k = run.len();
        for start in 0..k {
            let offset_from = run[start].byte_start;
            let sub_run = &run[start..];
            let paths = expand_reading_paths(sub_run);

            for path in &paths {
                // 1) 首字母缩写前缀：如从“报”起依次发出 b, bx, bxg, bxgf。
                let mut initials = String::with_capacity(sub_run.len());
                for (rel, &syllable) in path.iter().enumerate() {
                    initials.push(syllable.as_bytes()[0] as char);
                    if seen.insert(initials.clone()) {
                        out.push(PinyinSpanToken {
                            offset_from,
                            offset_to: sub_run[rel].byte_end,
                            text: initials.clone(),
                        });
                    }
                }

                // 2) 全拼拼接前缀：如从“报”起依次发出 b, ba, bao, baox, ..., baoxiao, ...（上限 32 字符）。
                let mut full = String::with_capacity(PINYIN_MAX_FULL_PREFIX_CHARS);
                'full_loop: for (rel, &syllable) in path.iter().enumerate() {
                    let offset_to = sub_run[rel].byte_end;
                    for b in syllable.bytes() {
                        if full.len() >= PINYIN_MAX_FULL_PREFIX_CHARS {
                            break 'full_loop;
                        }
                        full.push(b as char);
                        if seen.insert(full.clone()) {
                            out.push(PinyinSpanToken {
                                offset_from,
                                offset_to,
                                text: full.clone(),
                            });
                        }
                    }
                }
            }
        }
    }

    out
}

/// 在文件名中定位与单个纯 ASCII 字母拼音查询词相匹配的汉字 UTF-8 字节区间。
///
/// 同时支持首字母缩写前缀（如 `"bxgf"` 对应 `"报销规范"`）与全拼前缀（如 `"baoxiao"`
/// 对应 `"报销"`），并支持常见多音字（如 `"yinhang"` 命中 `"银行"`、`"xingdong"` 命中 `"行动"`）。
/// 返回的区间已通过 [`crate::normalize_ranges`] 排序并合并重叠段，可直接用于切片高亮；
/// 若 `token` 为空、包含非 ASCII 字母字符或未命中任何汉字串，则返回空列表。
///
/// # Examples
///
/// ```
/// use dowse::pinyin_match_char_ranges;
///
/// let name = "2026财务报销规范_终版.docx";
/// let ranges = pinyin_match_char_ranges(name, "bxgf");
/// assert_eq!(ranges.len(), 1);
/// assert_eq!(&name[ranges[0].clone()], "报销规范");
///
/// let full = pinyin_match_char_ranges(name, "baoxiao");
/// assert_eq!(full.len(), 1);
/// assert_eq!(&name[full[0].clone()], "报销");
/// ```
pub fn pinyin_match_char_ranges(name: &str, token: &str) -> Vec<Range<usize>> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let needle = token.to_ascii_lowercase();
    let needle_bytes = needle.as_bytes();
    let runs = extract_han_runs(name);
    if runs.is_empty() {
        return Vec::new();
    }

    let mut ranges: Vec<Range<usize>> = Vec::new();
    for run in &runs {
        let k = run.len();
        for start in 0..k {
            let sub_run = &run[start..];
            let paths = expand_reading_paths(sub_run);

            for path in &paths {
                // 全拼前缀匹配：一旦累计拼接长度达到 needle.len() 即判定并停止扩展，
                // 确保 "baoxiao" 只高亮 "报销" 而不会继续吞入后面的 "规范"。
                // 对长度 <= 2 的超短查询词（如 "go"），要求完整匹配整音节（acc == needle，如 "wu"），
                // 避免把单汉字长音节的半截 2 字母前缀（如 "公" -> "gong" 的 "go"）误高亮。
                if needle.len() <= PINYIN_MAX_FULL_PREFIX_CHARS {
                    let mut acc = String::with_capacity(PINYIN_MAX_FULL_PREFIX_CHARS);
                    for (rel, &syllable) in path.iter().enumerate() {
                        let remaining = PINYIN_MAX_FULL_PREFIX_CHARS - acc.len();
                        if syllable.len() <= remaining {
                            acc.push_str(syllable);
                        } else {
                            acc.push_str(&syllable[..remaining]);
                        }
                        if acc.len() >= needle.len() {
                            let full_matched = if needle.len() <= 2 {
                                acc == needle
                            } else {
                                acc.starts_with(&needle)
                            };
                            if full_matched {
                                ranges.push(run[start].byte_start..sub_run[rel].byte_end);
                            }
                            break;
                        }
                    }
                }

                // 首字母缩写前缀匹配：长度不超过剩余字数，且逐字首字母全等（如 "gs" -> "公司"、"bxgf" -> "报销规范"）。
                if needle.len() <= sub_run.len()
                    && (0..needle.len()).all(|off| path[off].as_bytes()[0] == needle_bytes[off])
                {
                    ranges.push(run[start].byte_start..sub_run[needle.len() - 1].byte_end);
                }
            }
        }
    }

    crate::normalize_ranges(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_texts(name: &str) -> HashSet<String> {
        let tokens = filename_pinyin_tokens(name);
        let unique: HashSet<String> = tokens.iter().map(|t| t.text.clone()).collect();
        assert_eq!(
            tokens.len(),
            unique.len(),
            "同一文件名产出的拼音词项必须已去重"
        );
        for tok in &tokens {
            assert!(name.is_char_boundary(tok.offset_from));
            assert!(name.is_char_boundary(tok.offset_to));
            assert!(tok.offset_from < tok.offset_to);
            assert!(tok.text.bytes().all(|b| b.is_ascii_lowercase()));
        }
        unique
    }

    #[test]
    fn emits_initials_and_full_pinyin_from_every_han_offset() {
        let terms = token_texts("2026财务报销规范_终版.docx");
        for expected in [
            "c", "cw", "cwb", "cwbx", "cwbxg", "cwbxgf", "b", "bx", "bxg", "bxgf", "g", "gf",
            "cai", "caiwu", "caiwub", "ba", "bao", "baox", "baoxi", "baoxia", "baoxiao",
            "baoxiaog", "gu", "gui", "guif", "guifa", "guifan", "zb", "zhongban",
        ] {
            assert!(
                terms.contains(expected),
                "应生成拼音词项 {expected:?}，实际集合大小 {}",
                terms.len()
            );
        }
    }

    #[test]
    fn handles_common_filename_heteronyms_with_bounded_expansion() {
        let bank = token_texts("银行对账单.xlsx");
        assert!(bank.contains("yinhang"), "银行应支持 hang 读音");
        assert!(bank.contains("yhdzd"), "银行对账单首字母应支持 yhdzd");
        assert!(bank.contains("dan"));
        assert!(bank.contains("shan"), "单应支持多音字 shan");

        let action = token_texts("行动方案.md");
        assert!(action.contains("xingdong"), "行动应支持 xing 读音");
        assert!(action.contains("xdfa"));

        // 密集多音字组合不会导致指数级爆炸（单段最多 4 条读音路径）。
        let dense = filename_pinyin_tokens("重庆银行长途调单传藏乐会校参差.docx");
        assert!(
            dense.len() < 3_000,
            "多音字密集文件名词项数必须受控，实际: {}",
            dense.len()
        );
    }

    #[test]
    fn caps_pathological_200_char_han_filename() {
        let long_name = format!("{}.txt", "报销规范财务审计".repeat(30));
        assert!(long_name.chars().count() > 200);
        let tokens = filename_pinyin_tokens(&long_name);
        // 单段封顶 24 字：首字母最多 O(24^2)，全拼前缀最多 24 * 32，总量远低于 1500。
        assert!(!tokens.is_empty());
        assert!(
            tokens.len() <= 1_500,
            "200 字超长文件名也应保持常数级上限，实际: {}",
            tokens.len()
        );
    }

    #[test]
    fn handles_umlaut_u_with_both_v_and_u_ascii_spellings() {
        let terms = token_texts("绿色战略方案.pdf");
        assert!(terms.contains("lvse"));
        assert!(terms.contains("luse"));
        assert!(terms.contains("zhanlve"));
        assert!(terms.contains("zhanlue"));
    }

    #[test]
    fn pinyin_match_char_ranges_highlights_exact_han_spans() {
        let name = "2026财务报销规范_终版.docx";

        let r_bxgf = pinyin_match_char_ranges(name, "bxgf");
        assert_eq!(
            r_bxgf.iter().map(|r| &name[r.clone()]).collect::<Vec<_>>(),
            vec!["报销规范"]
        );

        let r_cwbxgf = pinyin_match_char_ranges(name, "cwbxgf");
        assert_eq!(
            r_cwbxgf
                .iter()
                .map(|r| &name[r.clone()])
                .collect::<Vec<_>>(),
            vec!["财务报销规范"]
        );

        let r_baoxiao = pinyin_match_char_ranges(name, "baoxiao");
        assert_eq!(
            r_baoxiao
                .iter()
                .map(|r| &name[r.clone()])
                .collect::<Vec<_>>(),
            vec!["报销"]
        );

        let r_guifan = pinyin_match_char_ranges(name, "guifan");
        assert_eq!(
            r_guifan
                .iter()
                .map(|r| &name[r.clone()])
                .collect::<Vec<_>>(),
            vec!["规范"]
        );

        let bank = "银行对账单.xlsx";
        let r_yh = pinyin_match_char_ranges(bank, "yinhang");
        assert_eq!(
            r_yh.iter().map(|r| &bank[r.clone()]).collect::<Vec<_>>(),
            vec!["银行"]
        );

        // 2 字母半截单字全拼（如 "go" 对 "公[gong]"）不应误高亮，但双字首字母 "gs" 与完整音节 "wu" 正常高亮。
        let corp = "2026公司财务规范.docx";
        assert!(pinyin_match_char_ranges(corp, "go").is_empty());
        let r_gs = pinyin_match_char_ranges(corp, "gs");
        assert_eq!(
            r_gs.iter().map(|r| &corp[r.clone()]).collect::<Vec<_>>(),
            vec!["公司"]
        );
        let r_wu = pinyin_match_char_ranges(corp, "wu");
        assert_eq!(
            r_wu.iter().map(|r| &corp[r.clone()]).collect::<Vec<_>>(),
            vec!["务"]
        );
    }

    #[test]
    fn leading_heteronyms_do_not_starve_later_heteronyms_in_same_run() {
        let sched_bank = token_texts("长途调度银行对账单.xlsx");
        assert!(
            sched_bank.contains("yinhang") && sched_bank.contains("yhdzd"),
            "前序多音字（长、调）不应耗尽预算导致后段“银行”漏掉 yinhang/yhdzd"
        );
        let r = pinyin_match_char_ranges("长途调度银行对账单.xlsx", "yinhang");
        assert_eq!(
            r.iter()
                .map(|span| &"长途调度银行对账单.xlsx"[span.clone()])
                .collect::<Vec<_>>(),
            vec!["银行"]
        );

        let report = token_texts("年度重大会计行业报告.docx");
        assert!(
            report.contains("hangye") && report.contains("hybg"),
            "前序多音字（重、会）不应阻塞后段“行业报告”产出 hangye/hybg"
        );
    }
}
