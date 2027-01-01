//! 记住抽不出文字的文件，对账时不再每次重试。
//!
//! 这些文件不在索引里，对账会一直把它们当成新文件。记录放在当前代际的索引目录里：
//! 重建索引时自然清空，迁移索引时一起搬走。只存指纹，不存路径。

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;

use anyhow::Result;

use crate::index_snapshot::fingerprint;
use crate::rules::IndexRules;

const FILE_NAME: &str = "dowse-no-text.json";

/// 文件指纹 → 抽取时的状态。
type Files = BTreeMap<String, String>;

/// 一个根目录下抽不出文字的文件。
pub(crate) struct NoTextFiles {
    known: Files,
    /// 这次对账里还有效的记录；文件没了或变了的就此丢掉。
    current: Files,
    /// 会影响抽取结果的设置：程序版本、规则、是否开启 OCR。变了就全部重试。
    settings: String,
}

impl NoTextFiles {
    pub(crate) fn load(
        index_dir: &Path,
        root: &Path,
        rules: &IndexRules,
        ocr_enabled: bool,
    ) -> Result<Self> {
        // 多久保存一次、几个线程读，都跟抽取结果无关。
        let rules = IndexRules {
            save_every_min: 0,
            read_threads: 0,
            ..rules.clone()
        };
        Ok(Self {
            known: read(index_dir)?.remove(&root_key(root)).unwrap_or_default(),
            current: Files::new(),
            settings: format!(
                "{}|{ocr_enabled}|{}",
                env!("CARGO_PKG_VERSION"),
                serde_json::to_string(&rules)?
            ),
        })
    }

    fn state(&self, mtime: i64, size: u64) -> String {
        hex(fingerprint(&format!("{mtime}|{size}|{}", self.settings)))
    }

    /// 这个版本的文件是不是已经试过、没有文字。
    pub(crate) fn contains(&mut self, path: &Path, mtime: i64, size: u64) -> bool {
        let id = file_id(path);
        let state = self.state(mtime, size);
        if self.known.get(&id) != Some(&state) {
            return false;
        }
        self.current.insert(id, state);
        true
    }

    pub(crate) fn add(&mut self, path: &Path, mtime: i64, size: u64) {
        let state = self.state(mtime, size);
        self.current.insert(file_id(path), state);
    }

    /// 写回记录，顺带清掉已经移除的根。没有变化就不碰磁盘。
    pub(crate) fn save(&self, index_dir: &Path, root: &Path) -> Result<()> {
        if self.current == self.known {
            return Ok(());
        }
        let mut all = read(index_dir)?;
        let registered: Vec<String> = crate::meta::registered_roots(index_dir)?
            .iter()
            .map(|root| root_key(root))
            .collect();
        all.retain(|root, _| registered.contains(root));
        all.insert(root_key(root), self.current.clone());
        let file = crate::meta::active_tantivy_dir(index_dir)?.join(FILE_NAME);
        crate::meta::atomic_write_file(&file, &serde_json::to_vec(&all)?)
    }
}

fn root_key(root: &Path) -> String {
    file_id(&crate::meta::best_effort_normalize(root))
}

/// 文件路径的指纹，不区分大小写和 `\\?\` 前缀。
fn file_id(path: &Path) -> String {
    hex(fingerprint(&crate::meta::normalize_path_key(path)))
}

fn hex(id: u128) -> String {
    format!("{id:032x}")
}

/// 读不到或者读不懂就当没有记录，大不了重试一次。
fn read(index_dir: &Path) -> Result<HashMap<String, Files>> {
    let file = crate::meta::active_tantivy_dir(index_dir)?.join(FILE_NAME);
    Ok(std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default())
}

/// 文件现在读得到。被占用、没有权限的文件不能记下来：以后可能就读得到了，mtime 却不变。
pub(crate) fn is_readable(path: &Path) -> bool {
    // 打开云端占位文件会触发下载。
    !crate::cloud::is_cloud_placeholder_path(path)
        && std::fs::File::open(path).is_ok_and(|mut file| file.read(&mut [0]).is_ok())
}
