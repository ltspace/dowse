//! CLI 的语言选择与帮助文案翻译。
//!
//! 中文帮助直接来自 `main.rs` 里 clap 定义上的文档注释，译文和其他文案一样放在
//! `locales/*.po`。默认测试校验 `.po` 语法与重复词条（占位符由编译期校验），
//! 漏翻译、废弃词条与 `--help` 完整性检查作为 `#[ignore]` 译者审计按需运行：
//! `cargo test -p dowse --bin dowse cli_lang -- --ignored`。

use std::ffi::OsString;

use clap::{Arg, ArgAction, Command};
use dowse::i18n::{Lang, translation};

/// 决定界面语言：`--lang` > `DOWSE_LANG` > 系统界面语言。取值无效时顺延到下一级
/// （无效的 `--lang` 随后会被 clap 报错）。
///
/// 要赶在 clap 解析之前跑，因为 `--help` 的输出本身就得用对语言。
pub(crate) fn resolve(args: impl Iterator<Item = OsString>, env: Option<&str>) -> Lang {
    lang_from_args(args)
        .or_else(|| env.and_then(Lang::from_tag))
        .unwrap_or_else(Lang::detect_system)
}

fn lang_from_args(mut args: impl Iterator<Item = OsString>) -> Option<Lang> {
    while let Some(arg) = args.next() {
        let Some(arg) = arg.to_str() else { continue };
        if arg == "--" {
            return None;
        }
        if arg == "--lang" {
            return args.next()?.to_str().and_then(Lang::from_tag);
        }
        if let Some(value) = arg.strip_prefix("--lang=") {
            return Lang::from_tag(value);
        }
    }
    None
}

/// 把整棵命令树的帮助换成指定语言；中文是源文案，原样返回。
pub(crate) fn localize(cmd: Command, lang: Lang) -> Command {
    match lang {
        Lang::Zh => cmd,
        Lang::En | Lang::Fr => localize_at(cmd, true, lang),
    }
}

fn localize_at(mut cmd: Command, is_root: bool, lang: Lang) -> Command {
    let text = |zh: &str| translation(zh, lang);
    if let Some(about) = cmd.get_about().and_then(|about| text(&about.to_string())) {
        // 带示例的长说明只是在简介后面多一段，示例本身不用翻译。
        let example = cmd
            .get_long_about()
            .map(ToString::to_string)
            .and_then(|long| Some(long[long.find('`')?..].to_string()));
        cmd = cmd.about(about);
        if let Some(example) = example {
            let label = text(EXAMPLE).unwrap_or(EXAMPLE);
            cmd = cmd.long_about(format!("{about}\n\n{label} {example}"));
        }
    }
    cmd = cmd.mut_args(
        |arg| match arg.get_help().and_then(|help| text(&help.to_string())) {
            Some(help) => arg.help(help),
            None => arg,
        },
    );
    if lang != Lang::En {
        cmd = localize_clap_builtins(cmd, is_root, lang);
    }
    cmd.mut_subcommands(|sub| localize_at(sub, false, lang))
}

const EXAMPLE: &str = "示例：";
/// clap 自带的英文框架文案。
const CLAP_BUILTINS: [&str; 4] = ["Usage:", "Commands", "Print help", "Print version"];

/// clap 自带的英文框架文案（用法、命令标题、`-h`/`-V` 说明）换成指定语言。
fn localize_clap_builtins(cmd: Command, is_root: bool, lang: Lang) -> Command {
    let [usage, commands, help, version] =
        CLAP_BUILTINS.map(|text| translation(text, lang).unwrap_or(text));
    let mut cmd = cmd
        .help_template(format!(
            "{{about-with-newline}}\n{usage} {{usage}}\n\n{{all-args}}"
        ))
        .subcommand_help_heading(commands)
        .disable_help_flag(true)
        .arg(
            Arg::new("help")
                .short('h')
                .long("help")
                .action(ArgAction::Help)
                .help(help),
        );
    if is_root {
        cmd = cmd.disable_version_flag(true).arg(
            Arg::new("version")
                .short('V')
                .long("version")
                .action(ArgAction::Version)
                .help(version),
        );
    }
    cmd
}

#[cfg(test)]
#[path = "../../po.rs"]
mod po;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;
    use clap::CommandFactory;

    const PO_LANGS: [&str; 2] = ["en", "fr"];

    fn args(list: &[&str]) -> impl Iterator<Item = OsString> {
        list.iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn explicit_flag_wins_over_environment() {
        assert_eq!(
            resolve(args(&["status", "--lang", "fr"]), Some("en")),
            Lang::Fr
        );
        assert_eq!(
            resolve(args(&["--lang=zh", "status"]), Some("en")),
            Lang::Zh
        );
        assert_eq!(resolve(args(&["status"]), Some("fr-FR")), Lang::Fr);
        assert_eq!(
            resolve(args(&["search", "--", "--lang", "fr"]), Some("en")),
            Lang::En
        );
    }

    /// 收集整棵命令树里的帮助原文。
    fn collect_help(cmd: &Command, out: &mut BTreeSet<String>) {
        out.extend(cmd.get_about().map(ToString::to_string));
        out.extend(
            cmd.get_arguments()
                .filter_map(|arg| arg.get_help().map(ToString::to_string)),
        );
        for sub in cmd.get_subcommands() {
            collect_help(sub, out);
        }
    }

    /// 收集源码里 `tr!("…")` 和 `tr_str("…")` 的原文。
    fn collect_calls(dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_calls(&path, out);
                continue;
            }
            // 这几个文件里只有宏定义和注释里的示例。
            let skipped = ["tr.rs", "i18n.rs", "cli_lang.rs"];
            if skipped.iter().any(|name| path.ends_with(name)) {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for call in ["tr!(", "tr_str("] {
                for (at, _) in source.match_indices(call) {
                    let rest = source[at + call.len()..].trim_start();
                    let mut escaped = false;
                    let end = rest.char_indices().skip(1).find(|&(_, ch)| {
                        let closes = ch == '"' && !escaped;
                        escaped = ch == '\\' && !escaped;
                        closes
                    });
                    let literal = &rest[..end.expect("unterminated text").0 + 1];
                    let text = po::unquote(literal);
                    // 宏按字面量匹配译文，换一种转义写法就对不上了。
                    assert!(
                        text.as_deref().map(po::quote).as_deref() == Some(literal),
                        "{}: write this text as one plain string literal: {literal}",
                        path.display()
                    );
                    out.extend(text);
                }
            }
        }
    }

    #[test]
    fn po_files_are_valid_and_have_no_duplicates() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut problems = String::new();
        for lang in PO_LANGS {
            let file = root.join(format!("locales/{lang}.po"));
            let entries = po::parse(&std::fs::read_to_string(file).unwrap()).unwrap();
            let mut seen = BTreeSet::new();
            for (id, _) in entries {
                if !seen.insert(id.clone()) {
                    problems += &format!("{lang}.po, listed twice: {}\n", po::quote(&id));
                }
            }
        }
        assert!(problems.is_empty(), "\n{problems}");
    }

    #[test]
    #[ignore = "translator audit: run `cargo test -p dowse --bin dowse cli_lang -- --ignored`"]
    fn translations_match_the_texts_in_the_code() {
        let mut used = BTreeSet::from([EXAMPLE.to_string()]);
        used.extend(CLAP_BUILTINS.map(String::from));
        collect_help(&crate::Cli::command(), &mut used);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        collect_calls(&root.join("src"), &mut used);

        let mut problems = String::new();
        for lang in PO_LANGS {
            let file = root.join(format!("locales/{lang}.po"));
            let entries = po::parse(&std::fs::read_to_string(file).unwrap()).unwrap();
            let mut seen = BTreeSet::new();
            let mut translated = BTreeSet::new();
            for (id, text) in entries {
                if !used.contains(&id) {
                    problems += &format!("{lang}.po, no longer used: {}\n", po::quote(&id));
                }
                if !seen.insert(id.clone()) {
                    problems += &format!("{lang}.po, listed twice: {}\n", po::quote(&id));
                }
                if !text.is_empty() {
                    translated.insert(id);
                }
            }
            for id in used.difference(&translated) {
                problems += &format!(
                    "{lang}.po, missing:\nmsgid {}\nmsgstr \"\"\n",
                    po::quote(id)
                );
            }
        }
        assert!(problems.is_empty(), "\n{problems}");
    }

    #[test]
    #[ignore = "translator audit: run `cargo test -p dowse --bin dowse cli_lang -- --ignored`"]
    fn localized_help_has_no_chinese_left() {
        fn check(cmd: &mut Command) {
            for text in [cmd.render_help(), cmd.render_long_help()] {
                let text = text.to_string();
                assert!(
                    !text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                    "{text}"
                );
            }
            cmd.get_subcommands_mut().for_each(check);
        }
        for lang in [Lang::En, Lang::Fr] {
            let mut cmd = localize(crate::Cli::command(), lang);
            cmd.build();
            check(&mut cmd);
        }
    }

    #[test]
    fn localized_commands_still_parse() {
        for lang in [Lang::Zh, Lang::En, Lang::Fr] {
            let cmd = localize(crate::Cli::command(), lang);
            cmd.clone().debug_assert();
            let matches = cmd
                .try_get_matches_from([
                    "dowse", "roots", "set", "x", "--ocr", "false", "--lang", "fr",
                ])
                .unwrap();
            assert_eq!(matches.subcommand_name(), Some("roots"));
        }
    }
}
