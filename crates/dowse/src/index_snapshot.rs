//! 对账用的索引快照：每个文件只记指纹、mtime 和 size，不读正文。
//!
//! 路径来自词典，mtime/size 来自列式存储。以前要把每篇文档连同正文从存储里解压出来，
//! 再把完整路径留在内存里，百万文件的索引要读几分钟、占几百 MB。

use std::collections::hash_map::{DefaultHasher, Entry};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::Result;
use tantivy::schema::{Field, IndexRecordOption, Value};
use tantivy::{
    DocAddress, DocSet, Index, ReloadPolicy, Searcher, SegmentReader, TERMINATED, TantivyDocument,
    Term,
};

use crate::Fields;

/// 规范化路径的指纹，碰撞可以忽略。
type PathId = u128;

/// 文字的 128 位指纹。换了 Rust 版本可能会变。
pub(crate) fn fingerprint(text: &str) -> u128 {
    let half = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        (salt, text).hash(&mut hasher);
        u128::from(hasher.finish())
    };
    half(0) << 64 | half(1)
}

fn spelling(path: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

/// 索引里的一个文件。
struct IndexedFile {
    mtime: i64,
    size: u64,
    /// 路径原文的指纹，用来发现只改了大小写的文件；有重复记录时为 `None`。
    spelling: Option<u64>,
    address: DocAddress,
    seen: bool,
}

/// 磁盘上的文件跟索引比对的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Comparison {
    New,
    Changed,
    Same(DocAddress),
}

/// 某个根目录下全部已索引文件的快照。
pub(crate) struct IndexSnapshot {
    searcher: Searcher,
    fields: Fields,
    files: HashMap<PathId, IndexedFile>,
    /// 读过里面文字的视频和音频。
    media_text_read: HashSet<DocAddress>,
}

impl IndexSnapshot {
    pub(crate) fn load(index: &Index, root: &Path) -> Result<Self> {
        let searcher = open(index)?;
        let (_, fields) = crate::build_schema();
        let mut roots = vec![
            crate::meta::normalize_path_key(root),
            crate::meta::normalize_path_key(&crate::meta::best_effort_normalize(root)),
        ];
        roots.dedup();

        let mut files: HashMap<PathId, IndexedFile> = HashMap::new();
        let mut media_text_read = HashSet::new();
        let marker = Term::from_field_text(fields.kind, crate::indexer::MEDIA_TEXT_READ);
        for (segment, reader) in searcher.segment_readers().iter().enumerate() {
            let kinds = reader.inverted_index(fields.kind)?;
            if let Some(mut docs) = kinds.read_postings(&marker, IndexRecordOption::Basic)? {
                while docs.doc() != TERMINATED {
                    media_text_read.insert(DocAddress::new(segment as u32, docs.doc()));
                    docs.advance();
                }
            }
            let mtimes = reader.fast_fields().column_opt::<i64>("mtime")?;
            let sizes = reader.fast_fields().column_opt::<u64>("size")?;
            for_each_path_in(reader, fields.path, |path, doc| {
                let key = crate::meta::normalize_path_key(Path::new(path));
                if !roots.iter().any(|root| is_same_or_inside(&key, root)) {
                    return;
                }
                let file = IndexedFile {
                    mtime: mtimes.as_ref().and_then(|c| c.first(doc)).unwrap_or(0),
                    size: sizes.as_ref().and_then(|c| c.first(doc)).unwrap_or(0),
                    spelling: Some(spelling(path)),
                    address: DocAddress::new(segment as u32, doc),
                    seen: false,
                };
                match files.entry(fingerprint(&key)) {
                    Entry::Vacant(slot) => {
                        slot.insert(file);
                    }
                    // 同一个文件有几条记录（比如大小写不同）：重新收录一次就只剩一条。
                    Entry::Occupied(mut slot) => slot.get_mut().spelling = None,
                }
            })?;
        }
        Ok(Self {
            searcher,
            fields,
            files,
            media_text_read,
        })
    }

    /// 比对磁盘上的一个文件，并记下它还在。
    pub(crate) fn compare(&mut self, path: &Path, mtime: i64, size: u64) -> Comparison {
        let key = crate::meta::normalize_path_key(path);
        let Some(file) = self.files.get_mut(&fingerprint(&key)) else {
            return Comparison::New;
        };
        file.seen = true;
        if (file.mtime, file.size) == (mtime, size)
            && file.spelling == Some(spelling(&path.to_string_lossy()))
        {
            Comparison::Same(file.address)
        } else {
            Comparison::Changed
        }
    }

    /// 撤回 [`Self::compare`] 的记录：文件还在，但不该再留在索引里。
    pub(crate) fn forget(&mut self, path: &Path) {
        let key = crate::meta::normalize_path_key(path);
        if let Some(file) = self.files.get_mut(&fingerprint(&key)) {
            file.seen = false;
        }
    }

    /// 没有比对到的文件，也就是磁盘上已经没有的。
    pub(crate) fn missing(&self) -> Result<Vec<PathBuf>> {
        let mut gone: Vec<DocAddress> = self
            .files
            .values()
            .filter(|file| !file.seen)
            .map(|file| file.address)
            .collect();
        // 按存储顺序读，相邻的文档共用解压好的块。
        gone.sort_unstable();
        let mut paths = Vec::with_capacity(gone.len());
        for address in gone {
            let doc: TantivyDocument = self.searcher.doc(address)?;
            if let Some(path) = doc.get_first(self.fields.path).and_then(|v| v.as_str()) {
                paths.push(PathBuf::from(path));
            }
        }
        Ok(paths)
    }

    /// 收录这个视频或音频时读过里面的文字。
    pub(crate) fn media_text_read(&self, address: DocAddress) -> bool {
        self.media_text_read.contains(&address)
    }

    /// 索引里这篇文档还没有文字。
    pub(crate) fn is_blank(&self, address: DocAddress) -> Result<bool> {
        let doc: TantivyDocument = self.searcher.doc(address)?;
        Ok(doc
            .get_first(self.fields.content)
            .and_then(|v| v.as_str())
            .is_none_or(|text| text.trim().is_empty()))
    }
}

fn open(index: &Index) -> Result<Searcher> {
    let reader: tantivy::IndexReader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;
    Ok(reader.searcher())
}

/// 遍历索引里每个文件的路径，不读文档内容。
pub(crate) fn for_each_path(index: &Index, mut visit: impl FnMut(&str)) -> Result<()> {
    let path = crate::build_schema().1.path;
    for reader in open(index)?.segment_readers() {
        for_each_path_in(reader, path, |path, _| visit(path))?;
    }
    Ok(())
}

fn for_each_path_in(
    reader: &SegmentReader,
    field: Field,
    mut visit: impl FnMut(&str, u32),
) -> Result<()> {
    let inverted = reader.inverted_index(field)?;
    let mut terms = inverted.terms().stream()?;
    while terms.advance() {
        let Ok(path) = std::str::from_utf8(terms.key()) else {
            continue;
        };
        let mut docs =
            inverted.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
        while docs.doc() != TERMINATED {
            if !reader.is_deleted(docs.doc()) {
                visit(path, docs.doc());
            }
            docs.advance();
        }
    }
    Ok(())
}

/// 两边都是 [`crate::meta::normalize_path_key`] 的结果。
fn is_same_or_inside(key: &str, root: &str) -> bool {
    key.strip_prefix(root).is_some_and(|rest| {
        rest.is_empty() || root.ends_with(['\\', '/']) || rest.starts_with(['\\', '/'])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::doc;

    fn index_of(paths: &[(&str, i64, u64)]) -> Index {
        let (schema, fields) = crate::build_schema();
        let index = Index::create_in_ram(schema);
        crate::register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15_000_000).unwrap();
        for (path, mtime, size) in paths {
            writer
                .add_document(doc!(
                    fields.path => *path,
                    fields.mtime => *mtime,
                    fields.size => *size,
                    fields.kind => "text",
                    fields.content => "x",
                ))
                .unwrap();
            // 每篇一个段，顺带覆盖多段的情况。
            writer.commit().unwrap();
        }
        index
    }

    #[cfg(windows)]
    #[test]
    fn compares_files_and_lists_missing_ones() {
        let index = index_of(&[
            (r"\\?\E:\docs\same.txt", 1, 10),
            (r"\\?\E:\docs\edited.txt", 1, 10),
            (r"\\?\E:\docs\Renamed.txt", 1, 10),
            (r"\\?\E:\docs\gone.txt", 1, 10),
            (r"\\?\E:\docs\twice.txt", 1, 10),
            (r"\\?\E:\docs\TWICE.txt", 1, 10),
            (r"\\?\E:\docs2\neighbour.txt", 1, 10),
        ]);
        let mut snapshot = IndexSnapshot::load(&index, Path::new(r"E:\docs")).unwrap();
        let mut compare = |name: &str, mtime, size| {
            snapshot.compare(Path::new(&format!(r"\\?\E:\docs\{name}")), mtime, size)
        };
        assert!(matches!(compare("same.txt", 1, 10), Comparison::Same(_)));
        assert_eq!(compare("edited.txt", 2, 10), Comparison::Changed);
        assert_eq!(compare("renamed.txt", 1, 10), Comparison::Changed);
        assert_eq!(compare("twice.txt", 1, 10), Comparison::Changed);
        assert_eq!(compare("new.txt", 1, 10), Comparison::New);
        // 旁边名字相近的目录不受影响，消失的文件按原文返回。
        assert_eq!(
            snapshot.missing().unwrap(),
            [PathBuf::from(r"\\?\E:\docs\gone.txt")]
        );
        snapshot.forget(Path::new(r"E:\docs\same.txt"));
        assert_eq!(snapshot.missing().unwrap().len(), 2);

        let whole_drive = IndexSnapshot::load(&index, Path::new(r"E:\")).unwrap();
        assert_eq!(whole_drive.files.len(), 6);
        let mut paths = 0;
        for_each_path(&index, |_| paths += 1).unwrap();
        assert_eq!(paths, 7);
    }
}
