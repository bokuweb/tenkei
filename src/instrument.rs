use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    io::Write,
    ops::Range,
    path::Path,
};

use proc_macro2::{Span, TokenStream, TokenTree};
use serde::{Deserialize, Serialize};
use syn::{BinOp, ExprBinary, spanned::Spanned, visit::Visit};

const CALLEE: &str = "::tenkei::mutation::compare_scoped";

pub fn run(args: &[String]) -> Result<u8, Box<dyn Error>> {
    if let [flag, file] = args
        && flag == "--list"
    {
        let source = fs::read_to_string(file)?;
        println!("{}", serde_json::to_string_pretty(&candidates(&source)?)?);
        return Ok(0);
    }

    let mut file = None;
    let mut line = None;
    let mut column = None;
    let mut site = None;
    let mut plan = None;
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
            "--plan" => &mut plan,
            "--output" => &mut output,
            _ => return Err(format!("unexpected instrument option {flag:?}").into()),
        };
        if option.replace(value.as_str()).is_some() {
            return Err(format!("duplicate instrument option {flag:?}").into());
        }
    }
    let file = file.ok_or("instrument requires --file")?;
    let output = Path::new(output.ok_or("instrument requires --output")?);
    let plan = if let Some(plan) = plan {
        if line.is_some() || column.is_some() || site.is_some() {
            return Err(
                "instrument --plan cannot be combined with --line, --column, or --site".into(),
            );
        }
        serde_json::from_slice(&fs::read(plan)?)?
    } else {
        vec![Selection {
            line: line.ok_or("instrument requires --line")?.parse()?,
            column: column.ok_or("instrument requires --column")?.parse()?,
            site: site.ok_or("instrument requires --site")?.into(),
        }]
    };
    let rewritten = rewrite(&fs::read_to_string(file)?, &plan)?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(rewritten.as_bytes())?;
    temporary.persist_noclobber(output)?;
    Ok(0)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) site: String,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Candidate {
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) operator: &'static str,
}

pub(crate) fn candidates(source: &str) -> Result<Vec<Candidate>, Box<dyn Error>> {
    Ok(discover(source)?
        .into_values()
        .map(|comparison| comparison.candidate)
        .collect())
}

fn discover(source: &str) -> Result<BTreeMap<(usize, usize), LocatedComparison>, Box<dyn Error>> {
    let parsed = syn::parse_file(source)?;
    // syn strips the byte-order mark and shebang before assigning spans.
    let prefix = source
        .strip_prefix('\u{feff}')
        .map_or(0, |contents| source.len() - contents.len())
        + parsed.shebang.as_ref().map_or(0, String::len);
    let mut found = Comparisons {
        prefix,
        spans: Vec::new(),
    };
    found.visit_file(&parsed);
    let mut lines = vec![0];
    lines.extend(source.match_indices('\n').map(|(offset, _)| offset + 1));
    let mut inventory = BTreeMap::new();
    for spans in found.spans {
        if !spans.is_valid(source) {
            continue;
        }
        let line = lines.partition_point(|&offset| offset <= spans.operator.start);
        let column = spans.operator.start - lines[line - 1] + 1;
        let candidate = Candidate {
            line,
            column,
            operator: spans.token,
        };
        if inventory
            .insert((line, column), LocatedComparison { candidate, spans })
            .is_some()
        {
            return Err(format!(
                "ambiguous runtime comparison at line {line}, byte column {column}"
            )
            .into());
        }
    }
    Ok(inventory)
}

pub(crate) fn rewrite(source: &str, selections: &[Selection]) -> Result<String, Box<dyn Error>> {
    Ok(rewrite_with_spans(source, selections)?.source)
}

pub(crate) struct Rewritten {
    pub(crate) source: String,
    pub(crate) callee_ranges: BTreeMap<(usize, usize), String>,
}

pub(crate) fn rewrite_with_spans(
    source: &str,
    selections: &[Selection],
) -> Result<Rewritten, Box<dyn Error>> {
    if selections.is_empty() {
        return Err("instrument requires at least one mutation site".into());
    }
    let inventory = discover(source)?;
    let mut sites = BTreeSet::new();
    let mut positions = BTreeSet::new();
    let mut edits = Vec::new();
    for Selection { line, column, site } in selections {
        if site.is_empty() || site != site.trim() || site.chars().any(char::is_control) {
            return Err("instrument requires a nonblank mutation site name".into());
        }
        if !sites.insert(site) {
            return Err(format!("duplicate instrument mutation site {site:?}").into());
        }
        if !positions.insert((line, column)) {
            return Err(format!(
                "duplicate instrument position at line {line}, byte column {column}"
            )
            .into());
        }
        let comparison = inventory.get(&(*line, *column)).ok_or_else(|| {
            format!("expected a supported runtime comparison at line {line}, byte column {column}")
        })?;
        edits.extend(comparison.spans.edits(site));
    }

    // A child may share its parent's start, or end just before the parent's operator.
    // Open outer calls first, and close calls before consuming the next source token.
    edits.sort_unstable_by_key(|edit| (edit.range.start, edit.order));
    let mut rewritten = String::new();
    let mut callee_ranges = BTreeMap::new();
    let mut offset = 0;
    for edit in edits {
        let untouched = source
            .get(offset..edit.range.start)
            .ok_or("overlapping comparison edits")?;
        rewritten.push_str(untouched);
        if let Some(site) = edit.site {
            let start = rewritten.len();
            callee_ranges.insert((start, start + CALLEE.len()), site.to_owned());
        }
        rewritten.push_str(&edit.text);
        offset = edit.range.end;
    }
    rewritten.push_str(&source[offset..]);
    syn::parse_file(&rewritten)?;
    Ok(Rewritten {
        source: rewritten,
        callee_ranges,
    })
}

struct Comparisons {
    prefix: usize,
    spans: Vec<ComparisonSpans>,
}

struct LocatedComparison {
    candidate: Candidate,
    spans: ComparisonSpans,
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
    fn is_valid(&self, source: &str) -> bool {
        if self.left.is_empty()
            || self.right.is_empty()
            || self.left.end > self.operator.start
            || self.operator.end > self.right.start
            || source.get(self.operator.clone()) != Some(self.token)
            || source.get(self.operator.end..self.right.end).is_none()
        {
            return false;
        }
        let Some(left) = source.get(self.left.start..self.operator.start) else {
            return false;
        };
        left.parse::<TokenStream>().is_ok_and(|tokens| {
            !matches!(tokens.into_iter().next(), Some(TokenTree::Punct(punctuation)) if punctuation.as_char() == '#')
        })
    }

    fn edits<'a>(&self, site: &'a str) -> [Edit<'a>; 3] {
        [
            Edit {
                range: self.left.start..self.left.start,
                order: EditOrder::Open(Reverse(self.right.end)),
                text: format!(
                    "{CALLEE}({site:?}, ::tenkei::mutation::Comparison::{}, ",
                    self.name,
                ),
                site: Some(site),
            },
            Edit {
                range: self.operator.clone(),
                order: EditOrder::Operator,
                text: ",".into(),
                site: None,
            },
            Edit {
                range: self.right.end..self.right.end,
                order: EditOrder::Close,
                text: ")".into(),
                site: None,
            },
        ]
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum EditOrder {
    Close,
    Open(Reverse<usize>),
    Operator,
}

struct Edit<'a> {
    range: Range<usize>,
    order: EditOrder,
    text: String,
    site: Option<&'a str>,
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
            self.spans.push(ComparisonSpans {
                name,
                token,
                left: self.range(node.left.span()),
                operator: self.range(node.op.span()),
                right: self.range(node.right.span()),
            });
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
        rewrite(source, &[selection(source, operator, site)])
    }

    fn selection(source: &str, operator: &str, site: &str) -> Selection {
        let (line, column) = location(source, source.find(operator).unwrap());
        Selection {
            line,
            column,
            site: site.into(),
        }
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
        for (line, column) in [(0, 1), (1, 0), (2, 1)] {
            assert!(
                rewrite(
                    source,
                    &[Selection {
                        line,
                        column,
                        site: "site".into(),
                    }],
                )
                .is_err()
            );
        }
        assert!(instrument(source, "<=", "\tsite").is_err());
    }

    #[test]
    fn lists_runtime_candidates_in_source_order_with_utf8_byte_columns() {
        let source = concat!(
            "\u{feff}#!/usr/bin/env rust\r\n",
            "const fn fixed() -> bool { 1 == 2 }\r\n",
            "fn sample(café: i32) -> bool { (café <= 2) != (café > 4) }\r\n",
            "fn opaque() { assert!(3 == 4); }\r\n",
        );
        let listed: Vec<_> = discover(source)
            .unwrap()
            .into_values()
            .map(|record| serde_json::to_value(record.candidate).unwrap())
            .collect();
        let expected: Vec<_> = ["<=", "!=", "> 4"]
            .map(|token| {
                let (line, column) = location(source, source.find(token).unwrap());
                serde_json::json!({
                    "line": line,
                    "column": column,
                    "operator": token.trim_end_matches(" 4"),
                })
            })
            .into_iter()
            .collect();
        assert_eq!(listed, expected);
    }

    #[test]
    fn rewrites_nested_and_disjoint_sites_against_original_offsets() {
        let source = "fn sample() { let _ = (a() /* l */ < b()) == c(); let _ = d() != e(); }";
        let output = rewrite(
            source,
            &[
                selection(source, "!=", "disjoint"),
                selection(source, "<", "inner"),
                selection(source, "==", "outer"),
            ],
        )
        .unwrap();
        assert_eq!(
            output,
            concat!(
                "fn sample() { let _ = ::tenkei::mutation::compare_scoped(\"outer\", ",
                "::tenkei::mutation::Comparison::Equal, ",
                "(::tenkei::mutation::compare_scoped(\"inner\", ::tenkei::mutation::Comparison::Less, ",
                "a() /* l */ , b())) , c()); ",
                "let _ = ::tenkei::mutation::compare_scoped(\"disjoint\", ",
                "::tenkei::mutation::Comparison::NotEqual, d() , e()); }"
            )
        );
    }

    #[test]
    fn records_generated_callee_byte_ranges_in_nested_utf8_source() {
        let source = concat!(
            "\u{feff}#!/usr/bin/env rust\r\n",
            "// ::tenkei::mutation::compare_scoped\r\n",
            "fn sample(café: i32) -> bool { (café < 2) == true }\r\n",
        );
        let rewritten = rewrite_with_spans(
            source,
            &[
                selection(source, "<", "内側"),
                selection(source, "==", "外側"),
            ],
        )
        .unwrap();
        let expected = ["外側", "内側"].map(|site| {
            let start = rewritten
                .source
                .find(&format!("{CALLEE}({site:?}"))
                .unwrap();
            ((start, start + CALLEE.len()), site.to_owned())
        });
        for &(start, end) in rewritten.callee_ranges.keys() {
            assert_eq!(&rewritten.source[start..end], CALLEE);
        }
        assert_eq!(rewritten.callee_ranges, BTreeMap::from(expected));
    }

    #[test]
    fn batch_command_rejects_invalid_duplicate_and_mixed_inputs_before_creating_output() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("input.rs");
        let output = directory.path().join("output.rs");
        let plan = directory.path().join("plan.json");
        let source = "fn test() { let _ = 0 != 1; let _ = 3 == 4; }\n";
        fs::write(&input, source).unwrap();
        let args = [
            "--file".into(),
            input.to_str().unwrap().into(),
            "--plan".into(),
            plan.to_str().unwrap().into(),
            "--output".into(),
            output.to_str().unwrap().into(),
        ];
        let (_, first) = location(source, source.find("!=").unwrap());
        let (_, second) = location(source, source.find("==").unwrap());
        let valid = serde_json::json!({ "line": 1, "column": first, "site": "first" });
        for rejected in [
            serde_json::json!([]),
            serde_json::json!([valid, { "line": 1, "column": 0, "site": "missing" }]),
            serde_json::json!([valid, { "line": 1, "column": first, "site": "duplicate-position" }]),
            serde_json::json!([valid, { "line": 1, "column": second, "site": "first" }]),
            serde_json::json!([valid, { "line": 1, "column": second, "site": "proper", "extra": true }]),
        ] {
            fs::write(&plan, serde_json::to_vec(&rejected).unwrap()).unwrap();
            assert!(run(&args).is_err());
            assert!(!output.exists());
        }
        let valid_plan =
            serde_json::json!([valid, { "line": 1, "column": second, "site": "second" }]);
        fs::write(&plan, serde_json::to_vec(&valid_plan).unwrap()).unwrap();
        let mut mixed = args.to_vec();
        mixed.extend(["--site".into(), "explicit".into()]);
        assert!(run(&mixed).is_err());
        assert!(!output.exists());
        assert_eq!(run(&args).unwrap(), 0);
        let rewritten = fs::read_to_string(output).unwrap();
        assert!(rewritten.contains("compare_scoped(\"first\""));
        assert!(rewritten.contains("compare_scoped(\"second\""));
        assert_eq!(fs::read_to_string(input).unwrap(), source);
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
