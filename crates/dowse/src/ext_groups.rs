//! 浮窗筛选下拉用的预设文件类型分组。
//!
//! 图片分组是为里程碑 4 OCR 预留的：当前文本抽取管线（见 extract.rs）不产出
//! 图片文档，选中这组时索引里天然没有匹配项，是正常的空结果，不是错误——
//! schema v3 已经把 kind 字段捎带加上，就是为这天做准备（见 lib.rs 顶部注释）。

use std::collections::HashSet;
use std::sync::LazyLock;

/// 文档类：常见办公 / 标记文档格式。
pub const DOC: &[&str] = &[
    "md", "markdown", "txt", "pdf", "docx", "xlsx", "pptx", "html", "htm", "csv", "tsv", "rst",
    "adoc", "tex", "org",
];

/// 各种语言的源码和配置文件，按语言分组：都当纯文本读，都归"代码"筛选。
///
/// 收录（`extract`）和筛选共用这一张表，加语言只改这里；浮窗图标的那份在 `fileKind.ts`。
/// 一个扩展名归到它所在的项目，不看语法：`.xs` 像 C，但只出现在 Perl 模块里。
/// 常见二进制文件也用的扩展名不收，例如 `.vhd`（虚拟磁盘）。
const LANGUAGES: &[(&str, &[&str])] = &[
    ("Rust", &["rs"]),
    (
        "C / C++",
        &["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx", "inl"],
    ),
    ("C#", &["cs", "csx"]),
    ("Visual Basic", &["vb", "vbs", "bas"]),
    ("F#", &["fs", "fsi", "fsx"]),
    (
        ".NET",
        &[
            "sln", "csproj", "vbproj", "fsproj", "props", "targets", "xaml", "resx", "cshtml",
            "razor",
        ],
    ),
    ("Objective-C / MATLAB", &["m", "mm"]),
    ("Go", &["go"]),
    ("Java", &["java"]),
    ("Kotlin", &["kt", "kts"]),
    ("Groovy", &["groovy", "gradle"]),
    ("Scala", &["scala", "sbt"]),
    ("Swift", &["swift"]),
    ("Dart", &["dart"]),
    ("Zig", &["zig"]),
    ("Nim", &["nim"]),
    ("Python", &["py", "pyi", "pyw", "pyx", "pxd"]),
    ("Perl", &["pl", "pm", "pod", "t", "xs"]),
    ("Ruby", &["rb", "erb", "rake", "gemspec"]),
    ("PHP", &["php", "phtml"]),
    ("Lua", &["lua"]),
    ("Tcl", &["tcl"]),
    ("R", &["r", "rmd"]),
    ("Julia", &["jl"]),
    ("Fortran", &["f90", "f95", "f03", "f08", "for"]),
    ("Pascal / Delphi", &["pas", "dpr", "lpr"]),
    // `.srw` / `.srf` 也是三星 / 索尼的 RAW 照片：照片里有 NUL，抽取时会被当成二进制跳过。
    // `.pbl` 是二进制库，不收。
    (
        "PowerBuilder",
        &[
            "sra", "srd", "srf", "srj", "srm", "srp", "srq", "srs", "sru", "srw", "srx", "pbt",
            "pbw", "pbg", "pbr",
        ],
    ),
    ("Ada", &["adb", "ads"]),
    ("COBOL", &["cob", "cbl", "cpy"]),
    ("Haskell", &["hs", "lhs"]),
    ("OCaml", &["ml", "mli"]),
    ("Elixir / Erlang", &["ex", "exs", "erl", "hrl"]),
    ("Clojure", &["clj", "cljs", "cljc", "edn"]),
    ("Lisp / Scheme", &["lisp", "el", "scm", "rkt"]),
    ("Assembly", &["asm", "s"]),
    ("Verilog / VHDL", &["v", "sv", "svh", "vhdl"]),
    ("Solidity", &["sol"]),
    ("GDScript / QML", &["gd", "qml"]),
    ("JavaScript", &["js", "mjs", "cjs", "jsx", "coffee"]),
    ("TypeScript", &["ts", "mts", "cts", "tsx"]),
    ("Web components", &["vue", "svelte", "astro"]),
    ("Stylesheets", &["css", "scss", "sass", "less", "styl"]),
    (
        "Templates",
        &[
            "hbs", "ejs", "pug", "twig", "j2", "liquid", "mustache", "jsp", "asp", "aspx",
        ],
    ),
    ("Shell", &["sh", "bash", "zsh", "fish", "ksh", "awk"]),
    ("PowerShell", &["ps1", "psm1", "psd1"]),
    ("Batch", &["bat", "cmd"]),
    ("AutoHotkey / AutoIt", &["ahk", "au3"]),
    ("Vim", &["vim"]),
    ("SQL", &["sql"]),
    (
        "Shaders",
        &["glsl", "wgsl", "hlsl", "vert", "frag", "metal"],
    ),
    (
        "Data",
        &[
            "xml",
            "xsl",
            "xslt",
            "xsd",
            "json",
            "jsonc",
            "json5",
            "yaml",
            "yml",
            "toml",
            "properties",
        ],
    ),
    ("Schemas", &["graphql", "gql", "proto", "thrift"]),
    (
        "Build and infrastructure",
        &[
            "cmake",
            "mk",
            "bzl",
            "bazel",
            "dockerfile",
            "tf",
            "tfvars",
            "hcl",
            "nix",
        ],
    ),
    (
        "Git and editors",
        &["gitignore", "dockerignore", "editorconfig", "diff", "patch"],
    ),
];

/// 当纯文本读、又不归"代码"的扩展名。
/// 注意：刻意不包含 `env`（`.env`），避免把本地密钥配置默认收进全文索引。
const PLAIN_TEXT: &[&str] = &[
    "txt", "md", "markdown", "log", "csv", "tsv", "ini", "cfg", "conf", "html", "htm", "rst",
    "adoc", "tex", "org",
];

fn language_exts() -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().flat_map(|(_, exts)| exts.iter().copied())
}

/// 代码类：全部语言，加上有专用抽取格式的 `.ipynb`。
pub static CODE: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| language_exts().chain(["ipynb"]).collect());

static TEXT: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| language_exts().chain(PLAIN_TEXT.iter().copied()).collect());

/// 这个扩展名（小写、不含点）的文件当纯文本读。
pub(crate) fn is_text(ext: &str) -> bool {
    TEXT.contains(ext)
}

/// 图片类：里程碑 4 OCR 接入后才会真正入索引，现在选中这组只是搜不到东西。
pub const IMAGE: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp"];

/// 视频类：只按文件名和所在目录名收录（见 `media` 模块）。
/// 不含 `ts` / `mts`：它们跟 TypeScript 撞名，后者常见得多。
pub const VIDEO: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "wmv", "flv", "f4v", "mpg", "mpeg", "m2ts", "vob",
    "ogv", "3gp", "3g2", "divx", "asf", "rm", "rmvb", "mxf",
];

/// 音频类：同 [`VIDEO`]，只按文件名和所在目录名收录。
pub const AUDIO: &[&str] = &[
    "mp3", "m4a", "m4b", "aac", "flac", "wav", "ogg", "oga", "opus", "wma", "aiff", "aif", "alac",
    "ape", "wv", "mka", "amr", "ac3", "mid", "midi",
];

/// 按名字取预设分组的扩展名集合。`"all"`、`None`、未知名字都表示不筛选——
/// 浮窗前端传字符串过来，未知输入宽松地当"全部"处理，不报错。
///
/// # Examples
///
/// ```
/// use dowse::ext_group_by_name;
///
/// // "doc" 分组包含常见文档扩展名。
/// assert!(ext_group_by_name(Some("doc")).unwrap().contains(&"pdf"));
/// // "all"、未知名字、None 都表示不筛选。
/// assert_eq!(ext_group_by_name(Some("all")), None);
/// assert_eq!(ext_group_by_name(None), None);
/// ```
pub fn by_name(name: Option<&str>) -> Option<&'static [&'static str]> {
    match name {
        Some("doc") => Some(DOC),
        Some("code") => Some(&CODE),
        Some("image") => Some(IMAGE),
        Some("video") => Some(VIDEO),
        Some("audio") => Some(AUDIO),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_name_maps_known_groups() {
        assert_eq!(by_name(Some("doc")), Some(DOC));
        assert_eq!(by_name(Some("code")), Some(CODE.as_slice()));
        assert_eq!(by_name(Some("image")), Some(IMAGE));
        assert_eq!(by_name(Some("video")), Some(VIDEO));
        assert_eq!(by_name(Some("audio")), Some(AUDIO));
    }

    #[test]
    fn by_name_falls_back_to_none_for_all_or_unknown() {
        assert_eq!(by_name(Some("all")), None);
        assert_eq!(by_name(Some("bogus")), None);
        assert_eq!(by_name(None), None);
    }

    #[test]
    fn modern_extensions_and_ipynb_are_classified_without_env() {
        for code_ext in [
            "svelte",
            "astro",
            "kt",
            "kts",
            "swift",
            "dart",
            "zig",
            "scala",
            "r",
            "css",
            "scss",
            "sass",
            "less",
            "graphql",
            "gql",
            "proto",
            "tf",
            "tfvars",
            "hcl",
            "nix",
            "cmake",
            "gradle",
            "properties",
            "gitignore",
            "dockerignore",
            "editorconfig",
            "mjs",
            "cjs",
            "mts",
            "cts",
            "psm1",
            "psd1",
            "cmd",
            "glsl",
            "wgsl",
            "hlsl",
            "ipynb",
        ] {
            assert!(
                CODE.contains(&code_ext),
                "CODE 分组应包含现代开发扩展名 {code_ext}"
            );
        }
        for doc_ext in ["rst", "adoc", "tex", "org"] {
            assert!(DOC.contains(&doc_ext), "DOC 分组应包含文档扩展名 {doc_ext}");
        }
        assert!(!CODE.contains(&"env"));
        assert!(!is_text("env"));
        assert!(!DOC.contains(&"env"));
    }

    #[test]
    fn every_language_is_read_as_text_and_found_by_the_code_filter() {
        for ext in ["pl", "pm", "xs", "pas", "vb", "pyi", "cc", "jsx"] {
            assert!(is_text(ext) && CODE.contains(&ext), "{ext}");
        }
        // 每个扩展名只能归一种语言。
        let mut seen = HashSet::new();
        for (language, exts) in LANGUAGES {
            for ext in *exts {
                assert!(seen.insert(ext), "{language}: {ext} 重复");
                assert_eq!(*ext, ext.to_ascii_lowercase());
                assert!(!DOC.contains(ext) && !IMAGE.contains(ext), "{ext}");
            }
        }
        // 这些扩展名也用于二进制文件，不能默认收录。
        for ext in ["vhd", "dfm", "plist", "exe", "bak", "pbl"] {
            assert!(!is_text(ext), "{ext}");
        }
    }
}
