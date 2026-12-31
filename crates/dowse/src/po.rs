//! 读写 `locales/*.po`。`build.rs` 和检查译文是否同步的测试共用这个文件。

/// 转成 Rust / PO 通用的双引号字面量。
pub(crate) fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// [`quote`] 的逆操作，`literal` 含两端的引号。
pub(crate) fn unquote(literal: &str) -> Option<String> {
    let inner = literal.trim().strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        out.push(match ch {
            '\\' => match chars.next()? {
                'n' => '\n',
                't' => '\t',
                other @ ('"' | '\\') => other,
                _ => return None,
            },
            other => other,
        });
    }
    Some(out)
}

/// 解析出 `(原文, 译文)`。跳过文件头、作废条目和标了 `fuzzy` 的条目；没翻译的译文为空串。
pub(crate) fn parse(po: &str) -> Result<Vec<(String, String)>, String> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut in_id = false;
    let mut fuzzy = false;
    let mut skip = false;
    for (number, line) in po.lines().enumerate() {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix('#') {
            fuzzy |= comment.starts_with(',') && comment.contains("fuzzy");
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let bad = || format!("line {}: cannot read {line}", number + 1);
        let literal = if let Some(rest) = line.strip_prefix("msgid ") {
            entries.push(Default::default());
            in_id = true;
            skip = std::mem::take(&mut fuzzy);
            rest
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            in_id = false;
            rest
        } else {
            line
        };
        let text = unquote(literal).ok_or_else(bad)?;
        let (id, translation) = entries.last_mut().ok_or_else(bad)?;
        if in_id {
            id.push_str(&text);
        } else if !skip {
            translation.push_str(&text);
        }
    }
    entries.retain(|(id, _)| !id.is_empty());
    Ok(entries)
}
