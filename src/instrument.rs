use std::{error::Error, fs, io::Write, ops::Range, path::Path};

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::{BinOp, ExprBinary, spanned::Spanned, visit::Visit};

pub fn run(args: &[String]) -> Result<u8, Box<dyn Error>> {
    let mut file = None;
    let mut line = None;
    let mut column = None;
    let mut site = None;
    let mut output = None;
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(format!("instrument {} requires a value", pair[0]).into());
        };
        let option = match flag.as_str() {
            "--file" => &mut file,
            "--line" => &mut line,
            "--column" => &mut column,
            "--site" => &mut site,
            "--output" => &mut output,
            _ => return Err(format!("unexpected instrument option {flag:?}").into()),
        };
        if option.replace(value.as_str()).is_some() {
            return Err(format!("duplicate instrument option {flag:?}").into());
        }
    }
    let file = file.ok_or("instrument requires --file")?;
    let line = line.ok_or("instrument requires --line")?.parse()?;
    let column = column.ok_or("instrument requires --column")?.parse()?;
    let site = site.ok_or("instrument requires --site")?;
    let output = Path::new(output.ok_or("instrument requires --output")?);

    let rewritten = rewrite(&fs::read_to_string(file)?, line, column, site)?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(rewritten.as_bytes())?;
    temporary.persist_noclobber(output)?;
    Ok(0)
}

fn rewrite(source: &str, line: usize, column: usize, site: &str) -> Result<String, Box<dyn Error>> {
    if site.is_empty() || site != site.trim() || site.chars().any(char::is_control) {
        return Err("instrument requires a nonblank mutation site name".into());
    }
    let line = line.checked_sub(1).ok_or("instrument lines start at 1")?;
    let column = column
        .checked_sub(1)
        .ok_or("instrument columns start at 1")?;
    let mut line_start = 0;
    let target_line = source
        .split_inclusive('\n')
        .map(|line| {
            let start = line_start;
            line_start += line.len();
            (start, line)
        })
        .nth(line)
        .ok_or("line is outside the instrument input")?;
    let (start, text) = target_line;
    if column >= text.trim_end_matches(['\r', '\n']).len() || !text.is_char_boundary(column) {
        return Err("byte column is outside the instrument input line".into());
    }

    let parsed = syn::parse_file(source)?;
    // syn strips the byte-order mark and shebang before assigning spans.
    let prefix = source
        .strip_prefix('\u{feff}')
        .map_or(0, |contents| source.len() - contents.len())
        + parsed.shebang.as_ref().map_or(0, String::len);
    let mut found = Comparisons {
        offset: start + column,
        prefix,
        matches: Vec::new(),
    };
    found.visit_file(&parsed);
    let [comparison] = found.matches.as_slice() else {
        return Err(
            "expected one supported runtime comparison at the specified byte column".into(),
        );
    };
    comparison.replace(source, site)
}

struct Comparisons {
    offset: usize,
    prefix: usize,
    matches: Vec<ComparisonSpans>,
}

struct ComparisonSpans {
    name: &'static str,
    token: &'static str,
    left: Range<usize>,
    operator: Range<usize>,
    right: Range<usize>,
}

impl Comparisons {
    fn range(&self, span: Span) -> Range<usize> {
        let range = span.byte_range();
        self.prefix + range.start..self.prefix + range.end
    }
}

impl ComparisonSpans {
    fn replace(&self, source: &str, site: &str) -> Result<String, Box<dyn Error>> {
        if self.left.is_empty()
            || self.right.is_empty()
            || self.left.end > self.operator.start
            || self.operator.end > self.right.start
            || source.get(self.operator.clone()) != Some(self.token)
        {
            return Err("could not locate the complete comparison in the instrument input".into());
        }
        let left = source
            .get(self.left.start..self.operator.start)
            .ok_or("invalid left comparison operand span")?;
        if matches!(left.parse::<TokenStream>()?.into_iter().next(), Some(TokenTree::Punct(punctuation)) if punctuation.as_char() == '#')
        {
            return Err("instrument does not support attributed comparisons".into());
        }
        let right = source
            .get(self.operator.end..self.right.end)
            .ok_or("invalid right comparison operand span")?;
        let replacement = format!(
            "::tenkei::mutation::compare_scoped({site:?}, ::tenkei::mutation::Comparison::{}, {left},{right})",
            self.name,
        );
        let mut rewritten = source.to_owned();
        rewritten.replace_range(self.left.start..self.right.end, &replacement);
        syn::parse_file(&rewritten)?;
        Ok(rewritten)
    }
}

impl<'ast> Visit<'ast> for Comparisons {
    fn visit_expr_binary(&mut self, node: &'ast ExprBinary) {
        let representation = match node.op {
            BinOp::Eq(_) => Some(("Equal", "==")),
            BinOp::Ne(_) => Some(("NotEqual", "!=")),
            BinOp::Lt(_) => Some(("Less", "<")),
            BinOp::Le(_) => Some(("LessEqual", "<=")),
            BinOp::Gt(_) => Some(("Greater", ">")),
            BinOp::Ge(_) => Some(("GreaterEqual", ">=")),
            _ => None,
        };
        if let Some((name, token)) = representation
            && node.attrs.is_empty()
        {
            let operator = self.range(node.op.span());
            if operator.start == self.offset {
                self.matches.push(ComparisonSpans {
                    name,
                    token,
                    left: self.range(node.left.span()),
                    operator,
                    right: self.range(node.right.span()),
                });
            }
        }
        syn::visit::visit_expr_binary(self, node);
    }

    fn visit_item(&mut self, node: &'ast syn::Item) {
        match node {
            syn::Item::Const(_) | syn::Item::Static(_) => {}
            syn::Item::Fn(function) if function.sig.constness.is_some() => {}
            _ => syn::visit::visit_item(self, node),
        }
    }

    fn visit_impl_item(&mut self, node: &'ast syn::ImplItem) {
        match node {
            syn::ImplItem::Const(_) => {}
            syn::ImplItem::Fn(function) if function.sig.constness.is_some() => {}
            _ => syn::visit::visit_impl_item(self, node),
        }
    }

    fn visit_trait_item_const(&mut self, _: &'ast syn::TraitItemConst) {}

    fn visit_expr_const(&mut self, _: &'ast syn::ExprConst) {}

    fn visit_type_array(&mut self, _: &'ast syn::TypeArray) {}

    fn visit_generic_argument(&mut self, node: &'ast syn::GenericArgument) {
        if !matches!(
            node,
            syn::GenericArgument::Const(_) | syn::GenericArgument::AssocConst(_)
        ) {
            syn::visit::visit_generic_argument(self, node);
        }
    }

    fn visit_const_param(&mut self, _: &'ast syn::ConstParam) {}

    fn visit_variant(&mut self, node: &'ast syn::Variant) {
        self.visit_fields(&node.fields);
    }

    fn visit_expr_repeat(&mut self, node: &'ast syn::ExprRepeat) {
        self.visit_expr(&node.expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn location(source: &str, index: usize) -> (usize, usize) {
        let before = &source[..index];
        let line = before.bytes().filter(|&c| c == b'\n').count() + 1;
        let column = index - before.rfind('\n').map_or(0, |index| index + 1) + 1;
        (line, column)
    }

    fn instrument(source: &str, operator: &str, site: &str) -> Result<String, Box<dyn Error>> {
        let (line, column) = location(source, source.find(operator).unwrap());
        rewrite(source, line, column, site)
    }

    #[test]
    fn rewrites_only_the_exact_comparison_and_preserves_comments() {
        let source = "fn sample() { let _ = c() < (a() /* keep */ == /* here */ b()); }";
        let output = instrument(source, "==", "quoted \"site\"").unwrap();
        let expected = concat!(
            "fn sample() { let _ = c() < (",
            "::tenkei::mutation::compare_scoped(\"quoted \\\"site\\\"\", ",
            "::tenkei::mutation::Comparison::Equal, a() /* keep */ , /* here */ b())",
            "); }",
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn maps_all_supported_operators_in_bom_shebang_crlf_and_unicode_source() {
        for (operator, name) in [
            ("<", "Less"),
            ("<=", "LessEqual"),
            (">", "Greater"),
            (">=", "GreaterEqual"),
            ("==", "Equal"),
            ("!=", "NotEqual"),
        ] {
            let source = format!(
                "\u{feff}#!/usr/bin/env not-rust\r\nfn sample() {{ let café = 1; let _ = café {operator} 2; }}\r\n"
            );
            let output = instrument(&source, operator, "test.site").unwrap();
            let expected = format!(
                "\u{feff}#!/usr/bin/env not-rust\r\nfn sample() {{ let café = 1; let _ = ::tenkei::mutation::compare_scoped(\"test.site\", ::tenkei::mutation::Comparison::{name}, café , 2); }}\r\n"
            );
            assert_eq!(output, expected);
        }
    }

    #[test]
    fn rejects_noncomparison_macro_and_const_sites_and_invalid_coordinates() {
        for source in [
            "fn sample() { let _ = a + b; }",
            "fn sample() { assert!(a + b == 0); }",
            "fn sample() { #[cfg(any())] () == (); }",
            "const fn sample() -> bool { a + b == 0 }",
            "fn sample() { let _ = const { a + b == 0 }; }",
        ] {
            let operator = if source.contains("==") { "==" } else { "+" };
            assert!(instrument(source, operator, "site").is_err());
        }
        let source = "fn sample() { let _ = 1 <= 2; }";
        assert!(instrument(source, "=", "site").is_err());
        assert!(rewrite(source, 0, 1, "site").is_err());
        assert!(rewrite(source, 1, 0, "site").is_err());
        assert!(rewrite(source, 2, 1, "site").is_err());
        assert!(instrument(source, "<=", "\tsite").is_err());
    }

    #[test]
    fn command_creates_a_fresh_file_without_changing_input_or_existing_output() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("input.rs");
        let output = directory.path().join("output.rs");
        let source = "fn test() { let _ = 0 != 1; }\n";
        fs::write(&input, source).unwrap();
        let (_, column) = location(source, source.find("!=").unwrap());
        let mut args = [
            "--file".into(),
            input.to_str().unwrap().into(),
            "--line".into(),
            "1".into(),
            "--column".into(),
            (column + 1).to_string(),
            "--site".into(),
            "test.site".into(),
            "--output".into(),
            output.to_str().unwrap().into(),
        ];
        assert!(run(&args).is_err());
        assert!(!output.exists());
        args[5] = column.to_string();
        assert_eq!(run(&args).unwrap(), 0);
        let before = fs::read_to_string(&output).unwrap();
        assert_eq!(before, instrument(source, "!=", "test.site").unwrap());
        args[7] = "other.site".into();
        assert!(run(&args).is_err());
        assert_eq!(fs::read_to_string(&output).unwrap(), before);
        assert_eq!(fs::read_to_string(&input).unwrap(), source);
    }
}
