//! `oracle/no-oracle-disable`: an ESLint comment that would silence an oracle rule.

use oxc_ast::ast::{Comment, CommentKind};

use super::{Report, line_of, syntax::Module};

pub(super) fn check<'a>(module: &Module<'a>, report: &mut Report<'a>) {
    for comment in &module.program.comments {
        if silences(module, comment) {
            report.add(
                "no-oracle-disable",
                "oracleDisable",
                comment.span,
                "oracle checks cannot be disabled inline: fix what the rule reports",
            );
        }
    }
}

fn silences(module: &Module<'_>, comment: &Comment) -> bool {
    let text = module.text(comment.content_span());
    let directive = before_reason(text).trim();
    let end = directive
        .find(char::is_whitespace)
        .unwrap_or(directive.len());
    let (label, value) = directive.split_at(end);
    let is_block = comment.kind != CommentKind::Line;
    match label {
        "eslint-disable" => is_block && disables_oracle(value),
        "eslint-disable-next-line" => disables_oracle(value),
        "eslint-disable-line" => is_one_line(module, comment) && disables_oracle(value),
        // ESLint reads the configuration of `/* eslint rule: "off" */` from a block only.
        "eslint" => is_block && configures_oracle(text),
        _ => false,
    }
}

fn is_one_line(module: &Module<'_>, comment: &Comment) -> bool {
    line_of(module.source, comment.span.start) == line_of(module.source, comment.span.end)
}

/// A directive's text before the reason that ` -- ` starts.
fn before_reason(text: &str) -> &str {
    let mut from = 0;
    while let Some(found) = text[from..].find("--") {
        let start = from + found;
        let end = start
            + text[start..]
                .bytes()
                .take_while(|byte| *byte == b'-')
                .count();
        let before = text[..start].chars().next_back();
        if let Some(space) = before.filter(|c| c.is_whitespace())
            && text[end..].starts_with(char::is_whitespace)
        {
            return &text[..start - space.len_utf8()];
        }
        from = end;
    }
    text
}

/// Whether a directive's list names an oracle rule. A directive with no list silences all.
fn disables_oracle(list: &str) -> bool {
    let mut names = list
        .split(',')
        .map(|name| unquoted(name.trim()))
        .filter(|name| !name.is_empty())
        .peekable();
    names.peek().is_none() || names.any(|name| name.starts_with("oracle/"))
}

fn unquoted(name: &str) -> &str {
    ['\'', '"']
        .iter()
        .find_map(|quote| name.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(name)
}

/// Whether a configuration comment sets an `oracle/...:` key.
fn configures_oracle(text: &str) -> bool {
    text.match_indices("oracle/").any(|(start, prefix)| {
        let before = text[..start].trim_end_matches(['\'', '"']);
        let quotes = start - before.len();
        let starts_key = before.is_empty()
            || before.ends_with(|c: char| c.is_whitespace() || c == ',' || c == '{');
        let after = &text[start + prefix.len()..];
        let rest =
            after.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "_-".contains(c));
        let key = rest
            .strip_prefix(['\'', '"'])
            .unwrap_or(rest)
            .trim_start()
            .starts_with(':');
        quotes <= 1 && starts_key && rest.len() < after.len() && key
    })
}
