//! 把 `locales/*.po` 编进程序：每种语言生成一个宏，译文因此也由编译器检查占位符。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

#[path = "src/po.rs"]
mod po;

/// 与 `i18n::Lang` 的变体对应；英文排第一，其他语言缺的译文用它顶上。
const LANGS: [&str; 2] = ["en", "fr"];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/po.rs");
    println!("cargo::rerun-if-changed=locales");

    // 原文 → 各语言译文。
    let mut texts: BTreeMap<String, [String; LANGS.len()]> = BTreeMap::new();
    for (i, lang) in LANGS.iter().enumerate() {
        let path = format!("locales/{lang}.po");
        let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        for (id, text) in po::parse(&source).unwrap_or_else(|e| panic!("{path}: {e}")) {
            texts.entry(id).or_default()[i] = text;
        }
    }
    for (id, translations) in &mut texts {
        for i in 0..LANGS.len() {
            if translations[i].is_empty() {
                translations[i] = if translations[0].is_empty() {
                    id.clone()
                } else {
                    translations[0].clone()
                };
            }
        }
    }

    let mut macros = String::new();
    for (i, lang) in LANGS.iter().enumerate() {
        writeln!(macros, "macro_rules! tr_{lang} {{").unwrap();
        for (id, translations) in &texts {
            writeln!(
                macros,
                "    ($zh:tt {} $($args:tt)*) => {{ ::dowse_macros::format_at!($zh, {} $($args)*) }};",
                po::quote(id),
                po::quote(&translations[i]),
            )
            .unwrap();
        }
        // 还没登记的文案显示原文。
        macros.push_str("    ($zh:tt $($args:tt)*) => { ::std::format!($($args)*) };\n}\n");
    }

    let mut table = String::from("&[\n");
    for (id, translations) in &texts {
        let row: Vec<String> = translations.iter().map(|text| po::quote(text)).collect();
        writeln!(table, "    ({}, [{}]),", po::quote(id), row.join(", ")).unwrap();
    }
    table.push(']');

    let out = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(Path::new(&out).join("tr_macros.rs"), macros).expect("write tr_macros.rs");
    std::fs::write(Path::new(&out).join("tr_table.rs"), table).expect("write tr_table.rs");
}
