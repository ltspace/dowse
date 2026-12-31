# Translations of the command line

One file per language: `en.po`, `fr.po`. They hold every message, error, log line and help text of the `dowse` command. You can edit them by hand or with a tool such as Poedit or Weblate.

- `msgid` is the Chinese text exactly as it is written in the code. Do not change it.
- `msgstr` is the translation. If it is empty, dowse shows the English text, or the Chinese text if there is no English one.
- Keep the placeholders: `{}`, `{name}`, `{:.1}`. If the word order changes, number them: `{0}`, `{1}`. The build fails when a placeholder does not match.

## Adding or changing a text in the code

Write it in Chinese: `tr!("文档总数: {}", count)` with values, `tr_str("索引规则:")` without. Variables can be named inside the text: `tr!("失败: {e}")`.

Default `cargo test` validates `.po` syntax, duplicate keys, and compile-time placeholders, while allowing untranslated messages to fall back (`fr` -> `en` -> `zh`). Run `cargo test -p dowse --bin dowse cli_lang -- --ignored` for the translator audit (missing/unused `.po` entries and any untranslated `--help` text).

## Adding a language

Create the `.po` file, then add the language to `LANGS` in `build.rs`, to `Lang` and `translation` in `src/i18n.rs`, to `tr!` in `src/tr.rs`, and to the values accepted by `--lang` in `src/bin/dowse/main.rs`.
