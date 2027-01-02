//! 视频 / 音频文件：按名字收录，根目录开启 `media_text_enabled` 时再加上文件里的文字。
//!
//! 正文字段放最近两级父目录名（如 `videos\road-trip`），因为媒体文件常常
//! 靠目录归类：专辑、歌手、剧集名往往只出现在目录上，文件名里没有。

use std::path::{Component, Path};

use crate::ext_groups::{AUDIO, VIDEO};
use crate::meta::RootOptions;
use crate::rules::IndexRules;

/// 正文里收录的父目录级数（对应常见的"歌手\专辑"、"剧名\季"两级归类）。
const PARENT_DIR_LEVELS: usize = 2;

/// 视频返回 `"video"`，音频返回 `"audio"`（即索引里的 `kind` 值），其余返回 `None`。
/// 只看扩展名；用户在规则里声明为文本的扩展名仍按文本处理。
pub(crate) fn media_kind(path: &Path, rules: &IndexRules) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if rules.is_extra_text_ext(&ext) || crate::secret_guard::is_sensitive_path(path) {
        return None;
    }
    if VIDEO.contains(&ext.as_str()) {
        Some("video")
    } else if AUDIO.contains(&ext.as_str()) {
        Some("audio")
    } else {
        None
    }
}

/// 最近两级父目录名，不含盘符。直接放在盘根下的文件得到空串。
pub(crate) fn parent_dirs_text(path: &Path) -> String {
    let mut names: Vec<_> = path
        .parent()
        .into_iter()
        .flat_map(|dir| dir.components().rev())
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .take(PARENT_DIR_LEVELS)
        .collect();
    names.reverse();
    names.join(std::path::MAIN_SEPARATOR_STR)
}

/// 这个文件的文字该不该读：根目录开启了，而且是支持的格式。
pub(crate) fn wants_text(path: &Path, opts: RootOptions) -> bool {
    opts.effective_media_text_enabled()
        && (crate::subtitles::may_have_subtitles(path) || crate::audio_tags::may_have_tags(path))
        // 打开云端占位文件会把整个视频下载回来。
        && !crate::cloud::is_cloud_placeholder_path(path)
}

/// 视频里的字幕或 MP3 的标签；没有就是空串，打不开返回 `None`。
pub(crate) fn read_text(path: &Path) -> Option<String> {
    if crate::audio_tags::may_have_tags(path) {
        crate::audio_tags::extract(path)
    } else {
        crate::subtitles::extract(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_kind_covers_video_and_audio_but_not_typescript() {
        let rules = IndexRules::default();
        assert_eq!(media_kind(Path::new("a.WebM"), &rules), Some("video"));
        assert_eq!(media_kind(Path::new("a.opus"), &rules), Some("audio"));
        // `.ts` / `.mts` 也是视频容器扩展名，但这里一律当 TypeScript。
        assert_eq!(media_kind(Path::new("a.ts"), &rules), None);
        assert_eq!(media_kind(Path::new("a.mts"), &rules), None);
        assert_eq!(media_kind(Path::new("noext"), &rules), None);
    }

    #[cfg(windows)]
    #[test]
    fn parent_dirs_text_keeps_two_levels_without_the_drive() {
        let text = |p: &str| parent_dirs_text(Path::new(p));
        assert_eq!(text(r"\\?\D:\m\Artist\Album\01.mp3"), r"Artist\Album");
        assert_eq!(text(r"D:\videos\a.mp4"), "videos");
        assert_eq!(text(r"D:\a.mp4"), "");
    }
}
