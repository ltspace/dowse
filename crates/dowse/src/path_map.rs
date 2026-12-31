//! 以路径为键的表：同一个文件的不同写法（`\\?\` 前缀、大小写、分隔符、8.3 短名）
//! 可以直接查到，不用遍历整张表。每个键仍按原文保存。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::meta::{best_effort_normalize, lexical_same_path, normalize_path_key, path_is_same};

#[derive(Debug, Clone)]
pub(crate) struct PathMap<V> {
    /// 按归一写法的哈希分组；一组里几乎总是只有一条。
    groups: HashMap<u64, Vec<(String, V)>>,
    len: usize,
    /// 可能带 8.3 短名的键：归一写法对不上，要单独比。
    short: Vec<String>,
}

impl<V> Default for PathMap<V> {
    fn default() -> Self {
        Self {
            groups: HashMap::new(),
            len: 0,
            short: Vec::new(),
        }
    }
}

fn group_of(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    normalize_path_key(path).hash(&mut hasher);
    hasher.finish()
}

/// 这一段会不会是 8.3 短名（`RUNNER~1`、`REPORT~2.PNG`）。
fn is_short_name(name: &str) -> bool {
    name.len() <= 12
        && name
            .as_bytes()
            .windows(2)
            .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

fn has_short_name(path: &str) -> bool {
    cfg!(windows) && path.contains('~') && path.split(['/', '\\']).any(is_short_name)
}

/// 不访问磁盘就能断定两条路径不是同一个文件：文件名都不是短名，又不相同。
fn names_differ(a: &str, b: &str) -> bool {
    let name = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let (a, b) = (name(a), name(b));
    a != b && !is_short_name(&a) && !is_short_name(&b)
}

impl<V> PathMap<V> {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.groups
            .values()
            .flatten()
            .map(|(key, value)| (key, value))
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(key, _)| key)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    /// 只认键的原文。
    pub(crate) fn get(&self, key: &str) -> Option<&V> {
        let group = self.groups.get(&group_of(Path::new(key)))?;
        group.iter().find(|(k, _)| k == key).map(|(_, value)| value)
    }

    /// 只认键的原文。
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        let group = self.groups.get_mut(&group_of(Path::new(key)))?;
        group
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value)
    }

    #[cfg(test)]
    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// 键的原文已存在时替换它的值。
    pub(crate) fn insert(&mut self, key: String, value: V) {
        let group = self.groups.entry(group_of(Path::new(&key))).or_default();
        if let Some((_, old)) = group.iter_mut().find(|(k, _)| *k == key) {
            *old = value;
            return;
        }
        if has_short_name(&key) {
            self.short.push(key.clone());
        }
        group.push((key, value));
        self.len += 1;
    }

    pub(crate) fn insert_if_missing(&mut self, key: String, value: V) {
        if self.get(&key).is_none() {
            self.insert(key, value);
        }
    }

    /// 只认键的原文。
    pub(crate) fn remove(&mut self, key: &str) -> Option<V> {
        let id = group_of(Path::new(key));
        let group = self.groups.get_mut(&id)?;
        let at = group.iter().position(|(k, _)| k == key)?;
        let (_, value) = group.swap_remove(at);
        if group.is_empty() {
            self.groups.remove(&id);
        }
        self.len -= 1;
        if has_short_name(key) {
            self.short.retain(|k| k != key);
        }
        Some(value)
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&String, &mut V) -> bool) {
        self.groups.retain(|_, group| {
            group.retain_mut(|(key, value)| keep(key, value));
            !group.is_empty()
        });
        self.len = self.groups.values().map(Vec::len).sum();
        let mut short = std::mem::take(&mut self.short);
        short.retain(|key| self.get(key).is_some());
        self.short = short;
    }

    /// 与 `path` 指向同一个文件的所有键，写法不限。
    pub(crate) fn same_file(&self, path: &Path) -> Vec<String> {
        if self.is_empty() {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut look_up = |path: &Path| {
            for (key, _) in self.groups.get(&group_of(path)).into_iter().flatten() {
                if lexical_same_path(Path::new(key), path) && !found.contains(key) {
                    found.push(key.clone());
                }
            }
        };
        look_up(path);
        let raw = path.to_string_lossy();
        // 远程路径不展开：离线时会卡很久。
        if has_short_name(&raw) && !normalize_path_key(path).starts_with(r"\\") {
            look_up(&best_effort_normalize(path));
        }
        for key in &self.short {
            if !found.contains(key)
                && !names_differ(key, &raw)
                && path_is_same(Path::new(key), path)
            {
                found.push(key.clone());
            }
        }
        found
    }

    /// 删掉与 `path` 指向同一个文件、并且满足 `matches` 的条目。
    pub(crate) fn remove_same_file(
        &mut self,
        path: &Path,
        mut matches: impl FnMut(&str, &V) -> bool,
    ) {
        for key in self.same_file(path) {
            if self.get(&key).is_some_and(|value| matches(&key, value)) {
                self.remove(&key);
            }
        }
    }
}

impl<V> IntoIterator for PathMap<V> {
    type Item = (String, V);
    type IntoIter =
        std::iter::Flatten<std::collections::hash_map::IntoValues<u64, Vec<(String, V)>>>;

    fn into_iter(self) -> Self::IntoIter {
        self.groups.into_values().flatten()
    }
}

impl<V> FromIterator<(String, V)> for PathMap<V> {
    fn from_iter<I: IntoIterator<Item = (String, V)>>(items: I) -> Self {
        let mut map = Self::default();
        for (key, value) in items {
            map.insert(key, value);
        }
        map
    }
}

#[cfg(test)]
impl<V, Q: AsRef<str> + ?Sized> std::ops::Index<&Q> for PathMap<V> {
    type Output = V;

    fn index(&self, key: &Q) -> &V {
        self.get(key.as_ref()).expect("no such path")
    }
}

impl<V: Serialize> Serialize for PathMap<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for PathMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(HashMap::<String, V>::deserialize(deserializer)?
            .into_iter()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(keys: &[&str]) -> PathMap<u32> {
        (0..).zip(keys).map(|(i, k)| (k.to_string(), i)).collect()
    }

    #[test]
    fn exact_operations_only_match_the_same_spelling() {
        let mut map = map(&["/a/x.png", "/a/y.png"]);
        map.insert("/a/x.png".into(), 7);
        map.insert_if_missing("/a/y.png".into(), 9);
        assert_eq!((map.len(), map["/a/x.png"], map["/a/y.png"]), (2, 7, 1));
        assert_eq!(map.get("/a//x.png"), None);
        assert_eq!(map.remove("/a//x.png"), None);
        assert_eq!(map.remove("/a/x.png"), Some(7));
        assert_eq!(map.keys().collect::<Vec<_>>(), ["/a/y.png"]);
        map.retain(|_, value| *value != 1);
        assert!(map.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn finds_every_spelling_of_a_file() {
        let mut map = map(&[
            r"\\?\C:\Shots\A.png",
            r"c:\shots\a.png",
            r"C:\shots\ab.png",
            r"D:\shots\a.png",
        ]);
        let mut found = map.same_file(Path::new("C:/SHOTS/a.PNG"));
        found.sort();
        assert_eq!(found, [r"\\?\C:\Shots\A.png", r"c:\shots\a.png"]);
        map.remove_same_file(Path::new(r"C:\shots\a.png"), |_, value| *value == 0);
        assert_eq!(map.len(), 3);
        assert_eq!(
            map.same_file(Path::new(r"C:\shots\a.png")),
            [r"c:\shots\a.png"]
        );
    }

    #[test]
    fn json_is_a_plain_object() {
        let json = serde_json::to_string(&map(&["/a/x.png"])).unwrap();
        assert_eq!(json, r#"{"/a/x.png":0}"#);
        let back: PathMap<u32> = serde_json::from_str(&json).unwrap();
        assert_eq!(back["/a/x.png"], 0);
    }

    #[test]
    fn recognizes_short_names() {
        for name in ["RUNNER~1", "REPORT~2.PNG", "AB12~1.png"] {
            assert!(is_short_name(name), "{name}");
        }
        for name in ["~$notes.docx", "photo~final.png", "a-long-file-name~1.png"] {
            assert!(!is_short_name(name), "{name}");
        }
    }
}
