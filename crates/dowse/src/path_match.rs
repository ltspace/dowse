//! 按路径查单个文件或整棵目录，不区分大小写、`/` 与 `\`、带不带 `\\?\` 前缀。
//!
//! 每收录一个文件都要先删掉它的旧文档，这个删除条件会一直留在写入端的内存里，直到提交。
//! 用正则表达的话，每条编译后约 1 MB，一次同步几万个文件就是几十 GB；这里只存路径本身。

use std::path::Path;

use tantivy::index::SegmentReader;
use tantivy::query::{
    AutomatonWeight, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight,
};
use tantivy::schema::Field;
use tantivy::{DocId, Score};
use tantivy_fst::Automaton;

const VERBATIM: &[u8] = br"\\?\";
const VERBATIM_UNC: &[u8] = br"\\?\UNC\";

/// 逐字节匹配一条绝对路径的自动机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathMatcher {
    unc: bool,
    /// 连同目录里的全部内容一起匹配。
    tree: bool,
    /// `C:\dir\file`，或网络路径开头两个反斜杠之后的 `server\share\file`。
    text: Box<str>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum State {
    /// 可有可无的前缀，已匹配的字节数。
    Head(usize),
    /// 正文：已匹配的字节数，加上当前字符已读到的字节。
    Body {
        pos: usize,
        partial: [u8; 4],
        len: usize,
    },
    /// 目录路径后面的分隔符：还差一个名字。
    Separator,
    /// 目录里的内容，后面是什么都匹配。
    Inside,
    Dead,
}

const BODY: State = State::Body {
    pos: 0,
    partial: [0; 4],
    len: 0,
};

impl PathMatcher {
    /// 同 [`Self::new`]，还匹配这个目录里的全部内容。
    pub(crate) fn tree(path: &str) -> Option<Self> {
        Self::new(path).map(|matcher| Self {
            tree: true,
            ..matcher
        })
    }

    /// 只支持盘符路径和网络路径，且不能是盘根本身；其它写法返回 `None`。
    pub(crate) fn new(path: &str) -> Option<Self> {
        let clean = crate::display_path(path);
        let bytes = clean.as_bytes();
        let is_sep = |i: usize| matches!(bytes.get(i), Some(b'\\' | b'/'));
        let (unc, rest) = if is_sep(0) && is_sep(1) {
            (true, &clean[2..])
        } else if bytes.first().is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(1) == Some(&b':')
            && is_sep(2)
        {
            (false, &clean[..])
        } else {
            return None;
        };
        let parts: Vec<&str> = rest.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
        // `.`、`..` 要先化简，交给通用的写法处理。
        if parts.len() < 2 || parts.iter().any(|p| matches!(*p, "." | "..")) {
            return None;
        }
        Some(Self {
            unc,
            tree: false,
            text: parts.join(r"\").into(),
        })
    }

    fn head(&self) -> &'static [u8] {
        if self.unc { VERBATIM_UNC } else { VERBATIM }
    }

    fn accept_body(&self, pos: usize, mut partial: [u8; 4], len: usize, byte: u8) -> State {
        let Some(expected) = self.text[pos..].chars().next() else {
            return if self.tree && matches!(byte, b'\\' | b'/') {
                State::Separator
            } else {
                State::Dead
            };
        };
        partial[len] = byte;
        let len = len + 1;
        let next = State::Body {
            pos: pos + expected.len_utf8(),
            partial: [0; 4],
            len: 0,
        };
        if expected == '\\' {
            return if matches!(byte, b'\\' | b'/') {
                next
            } else {
                State::Dead
            };
        }
        for variant in case_variants(expected).into_iter().flatten() {
            let mut buf = [0u8; 4];
            let variant = variant.encode_utf8(&mut buf).as_bytes();
            if variant == &partial[..len] {
                return next;
            }
            if variant.starts_with(&partial[..len]) {
                return State::Body { pos, partial, len };
            }
        }
        State::Dead
    }
}

/// 字符本身和它的大小写形式；一个字符变成多个的（`ß` → `SS`）不算。
fn case_variants(ch: char) -> [Option<char>; 3] {
    fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
        let first = chars.next();
        first.filter(|_| chars.next().is_none())
    }
    match (single(ch.to_lowercase()), single(ch.to_uppercase())) {
        (Some(lower), Some(upper)) => [Some(ch), Some(lower), Some(upper)],
        _ => [Some(ch), None, None],
    }
}

impl Automaton for PathMatcher {
    type State = State;

    fn start(&self) -> State {
        State::Head(0)
    }

    fn is_match(&self, state: &State) -> bool {
        match state {
            State::Body { pos, len: 0, .. } => *pos == self.text.len(),
            State::Inside => true,
            _ => false,
        }
    }

    fn will_always_match(&self, state: &State) -> bool {
        matches!(state, State::Inside)
    }

    fn can_match(&self, state: &State) -> bool {
        !matches!(state, State::Dead)
    }

    fn accept(&self, state: &State, byte: u8) -> State {
        match *state {
            State::Dead => State::Dead,
            State::Separator | State::Inside => State::Inside,
            State::Body { pos, partial, len } => self.accept_body(pos, partial, len, byte),
            State::Head(at) => {
                let head = self.head();
                // 网络路径的开头两个分隔符也可以写成 `//`。
                if head[at].eq_ignore_ascii_case(&byte) || (self.unc && at < 2 && byte == b'/') {
                    if at + 1 == head.len() {
                        BODY
                    } else {
                        State::Head(at + 1)
                    }
                } else if at == if self.unc { 2 } else { 0 } {
                    // 没有 `\\?\` 前缀，直接就是正文。
                    self.accept(&BODY, byte)
                } else {
                    State::Dead
                }
            }
        }
    }
}

/// 匹配路径等于 [`PathMatcher`] 的文档。
#[derive(Debug, Clone)]
pub(crate) struct PathQuery {
    pub field: Field,
    pub matcher: PathMatcher,
}

impl Query for PathQuery {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(PathWeight(AutomatonWeight::new(
            self.field,
            self.matcher.clone(),
        ))))
    }
}

struct PathWeight(AutomatonWeight<PathMatcher>);

impl Weight for PathWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        // 绝大多数段里没有这个文件，不必为每个段分配一张文档位图。
        if self.0.get_match_term_infos(reader)?.is_empty() {
            return Ok(Box::new(EmptyScorer));
        }
        self.0.scorer(reader, boost)
    }

    fn explain(&self, reader: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.0.explain(reader, doc)
    }
}

/// 同 [`path_query`]，还包括目录里的全部内容。
pub(crate) fn tree_query(field: Field, dir: &Path) -> Option<Box<dyn Query>> {
    let matcher = PathMatcher::tree(&dir.to_string_lossy())?;
    Some(Box::new(PathQuery { field, matcher }))
}

/// `path` 能用 [`PathMatcher`] 表示时返回对应的查询。
pub(crate) fn path_query(field: Field, path: &Path) -> Option<Box<dyn Query>> {
    let matcher = PathMatcher::new(&path.to_string_lossy())?;
    Some(Box::new(PathQuery { field, matcher }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(matcher: &PathMatcher, text: &str) -> bool {
        let mut state = matcher.start();
        for byte in text.bytes() {
            state = matcher.accept(&state, byte);
            if !matcher.can_match(&state) {
                return false;
            }
        }
        matcher.is_match(&state)
    }

    /// 跟原来的正则写法逐一对照。
    #[test]
    fn agrees_with_the_regex_form() {
        let paths = [
            r"C:\Docs\a.txt",
            r"c:/docs/A.TXT",
            r"\\?\C:\Docs\a.txt",
            r"\\?\c:\DOCS\a.txt",
            r"C:\Docs\a.txt2",
            r"C:\Docs\a_txt",
            r"C:\Docs\a.tx",
            r"C:\Docs\a.txt\sub",
            r"C:\Docs\a.txt\",
            r"\\?\c:\docs\A.txt/Été\中文.md",
            r"C:\Docs",
            r"D:\Docs\a.txt",
            r"C:\Été\œuvre (1) [x]+$.md",
            r"\\?\C:\éTÉ\Œuvre (1) [X]+$.md",
            r"C:\Ete\œuvre (1) [x]+$.md",
            r"C:\中文\笔记.md",
            r"\\?\C:\中文\笔记.MD",
            r"C:\Straße\x",
            r"C:\STRASSE\x",
            r"\\nas\media\a.jpg",
            r"//NAS/media/a.jpg",
            r"\\?\UNC\nas\media\A.jpg",
            r"\\?\unc\nas\media\a.jpg",
            r"\\nas\media\b.jpg",
            r"\\?\nas\media\a.jpg",
        ];
        let mut positive = 0;
        for target in paths {
            let Some(matcher) = PathMatcher::new(target) else {
                // 这两种少见写法仍交给正则。
                assert!(
                    [r"\\?\nas\media\a.jpg", r"\\?\unc\nas\media\a.jpg"].contains(&target),
                    "{target}"
                );
                continue;
            };
            for matcher in [matcher, PathMatcher::tree(target).unwrap()] {
                let pattern = crate::searcher::path_regex_pattern(target, matcher.tree).unwrap();
                let regex = tantivy_fst::Regex::new(&pattern).unwrap();
                for text in paths {
                    let mut state = regex.start();
                    for byte in text.bytes() {
                        state = regex.accept(&state, byte);
                    }
                    let expected = regex.is_match(&state);
                    assert_eq!(matches(&matcher, text), expected, "{matcher:?} / {text}");
                    positive += usize::from(expected);
                }
            }
        }
        assert!(positive > paths.len(), "应有不同写法互相匹配");
    }

    #[test]
    fn unsupported_forms_are_left_to_the_regex() {
        for path in [r"C:\", "C:", "a.txt", r"\a\b", r"C:\a\..\b", ""] {
            assert_eq!(PathMatcher::new(path), None, "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn exact_tilde_and_canonical_tree_queries_stay_single_path_query() {
        let (_, fields) = crate::build_schema();
        let tilde_file = Path::new(r"C:\Docs\~$report.docx");
        let exact = crate::searcher::build_path_exact_query(fields.path, tilde_file);
        assert!(
            format!("{exact:?}").starts_with("PathQuery"),
            "literal ~ path should return a single PathQuery, got: {exact:?}"
        );

        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let tree = crate::searcher::build_path_tree_query(fields.path, &canonical);
        assert!(
            format!("{tree:?}").starts_with("PathQuery"),
            "canonical dir should return a single PathQuery, got: {tree:?}"
        );
    }
}
