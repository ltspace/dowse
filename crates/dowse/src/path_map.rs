//! 以路径为键的表：同一个文件的不同写法（`\\?\` 前缀、大小写、分隔符、8.3 短名）
//! 可以直接查到，不用遍历整张表。每个键仍按原文保存。

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::meta::{
    best_effort_normalize, lexical_is_same_or_inside, lexical_same_path, normalize_path_key,
    path_is_same, path_is_same_or_inside,
};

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

/// 归一写法拆成的各段，盘符也算一段。
fn segments(path: &Path) -> Vec<String> {
    normalize_path_key(path)
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect()
}

/// 不分配内存就能断定 `key` 不在 `dir`（归一写法的各段）里面；拿不准时返回 `false`。
/// 只处理带盘符的 `\\?\` 路径，也就是 Windows 上几乎所有的键。
fn clearly_outside(key: &str, dir: &[String]) -> bool {
    let Some(rest) = key.strip_prefix(r"\\?\") else {
        return false;
    };
    if !cfg!(windows) || rest.as_bytes().get(1) != Some(&b':') || rest.contains("..") {
        return false;
    }
    let mut parts = rest
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".");
    dir.iter().any(|expected| {
        !parts.next().is_some_and(|part| {
            part.eq_ignore_ascii_case(expected)
                || (!part.is_ascii() && part.to_lowercase() == *expected)
        })
    })
}

/// 展开短名后，`key` 有没有可能在 `dir` 里面：每一段要么相同，要么至少一边是短名。
fn could_be_inside(key: &str, dir: &[String]) -> bool {
    let key = segments(Path::new(key));
    key.len() >= dir.len()
        && key
            .iter()
            .zip(dir)
            .all(|(a, b)| a == b || is_short_name(a) || is_short_name(b))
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

    /// 删掉目录 `dir` 本身和它里面的所有条目，写法不限。
    ///
    /// 短名最多展开一次 `dir`，外加少数对得上的短名键：逐个键去问磁盘的话，
    /// 几十万条要花几十秒。
    pub(crate) fn remove_inside(&mut self, dir: &Path) {
        if self.is_empty() {
            return;
        }
        let mut spellings = vec![dir.to_path_buf()];
        if has_short_name(&dir.to_string_lossy()) {
            let expanded = best_effort_normalize(dir);
            if !lexical_same_path(&expanded, dir) {
                spellings.push(expanded);
            }
        }
        let spellings: Vec<_> = spellings
            .into_iter()
            .map(|dir| (segments(&dir), dir))
            .collect();
        let short_inside: HashSet<String> = self
            .short
            .iter()
            .filter(|key| {
                spellings.iter().any(|(parts, dir)| {
                    could_be_inside(key, parts) && path_is_same_or_inside(Path::new(key), dir)
                })
            })
            .cloned()
            .collect();
        self.retain(|key, _| {
            !short_inside.contains(key)
                && !spellings.iter().any(|(parts, dir)| {
                    !clearly_outside(key, parts) && lexical_is_same_or_inside(Path::new(key), dir)
                })
        });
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

    #[cfg(windows)]
    #[test]
    fn remove_inside_matches_the_path_comparison() {
        let keys = [
            r"\\?\C:\Shots\Été\A.png",
            r"c:/shots/ÉTÉ/sub/b.png",
            r"\\?\C:\Shots\Étés\a.png",
            r"\\?\C:\Shots\.\Été\\c.png",
            r"\\?\C:\Shots\x\..\Été\d.png",
            r"\\?\C:\Shots",
            r"\\?\D:\Shots\Été\a.png",
            r"\\?\UNC\srv\share\Été\a.png",
            r"C:\shots\note~final.png",
        ];
        for dir in [
            r"C:\shots\été",
            r"\\?\C:\Shots\ÉTÉ\",
            r"C:\",
            r"\\srv\share",
            r"C:\shots\abc~1",
        ] {
            let dir = Path::new(dir);
            let mut map = map(&keys);
            map.remove_inside(dir);
            let mut left: Vec<_> = map.keys().map(String::as_str).collect();
            left.sort();
            let mut expected = keys.to_vec();
            expected.retain(|key| !path_is_same_or_inside(Path::new(key), dir));
            expected.sort();
            assert_eq!(left, expected, "{}", dir.display());
            assert_eq!(map.len(), expected.len());
        }
    }

    /// 目录或键任意一边写成 8.3 短名时也要认得出来。
    #[cfg(windows)]
    #[test]
    fn remove_inside_expands_short_names() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;

        let temp = tempfile::tempdir().unwrap();
        let long = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("a long folder name");
        std::fs::create_dir(&long).unwrap();
        std::fs::write(long.join("a.png"), "x").unwrap();
        let wide: Vec<u16> = long.as_os_str().encode_wide().chain([0]).collect();
        let mut buffer = [0u16; 1024];
        let len =
            unsafe { GetShortPathNameW(windows::core::PCWSTR(wide.as_ptr()), Some(&mut buffer)) }
                as usize;
        let short = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
        if !has_short_name(&short.file_name().unwrap_or_default().to_string_lossy()) {
            eprintln!("这个卷不生成 8.3 短名，跳过");
            return;
        }
        for (key, dir) in [(&long, &short), (&short, &long), (&short, &short)] {
            let inside = key.join("a.png");
            let other = temp.path().join("other.png");
            let mut map = map(&[&inside.to_string_lossy(), &other.to_string_lossy()]);
            map.remove_inside(dir);
            assert_eq!(map.keys().collect::<Vec<_>>(), [&*other.to_string_lossy()]);
        }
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
