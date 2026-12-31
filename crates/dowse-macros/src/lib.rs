//! dowse 内部使用的过程宏，只在编译期运行，不进最终程序。

use proc_macro::{Delimiter, Group, TokenStream, TokenTree};

/// `format_at!(原文, 译文, 参数…)`：等于 `format!(译文, 参数…)`，但译文里的 `{name}`
/// 在原文所在的位置查找变量。
///
/// 译文是由 `macro_rules!` 生成的字面量，按卫生规则看不到调用处的变量，只能靠过程宏改位置。
#[proc_macro]
pub fn format_at(input: TokenStream) -> TokenStream {
    let mut tokens = input.into_iter();
    let (Some(source), Some(_comma), Some(mut text)) =
        (tokens.next(), tokens.next(), tokens.next())
    else {
        return "::std::compile_error!(\"format_at!(source, text, args…)\")"
            .parse()
            .expect("valid tokens");
    };
    text.set_span(source.span());
    let args = std::iter::once(text).chain(tokens).collect();
    let mut output: TokenStream = "::std::format!".parse().expect("valid tokens");
    output.extend([TokenTree::from(Group::new(Delimiter::Parenthesis, args))]);
    output
}
