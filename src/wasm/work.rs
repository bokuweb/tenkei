use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{BinaryExpression, Statement},
};
use oxc_ast_visit::VisitJs;
use oxc_span::{GetSpan, Span};
use serde::Serialize;
use std::{cmp::Reverse, ops::Range};
use wasm_bindgen::prelude::*;

#[derive(Default)]
struct Sites(Vec<(usize, &'static str)>);

impl<'a> VisitJs<'a> for Sites {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        let count = match kind {
            AstKind::BinaryExpression(_) | AstKind::LogicalExpression(_) => true,
            AstKind::UnaryExpression(node) => node.operator.as_str() == "!",
            _ => false,
        };
        if count {
            let span = kind.span();
            self.0
                .push((span.start as usize, "(__tenkeiGapEvaluation(),("));
            self.0.push((span.end as usize, "))"));
        }
    }
}

#[wasm_bindgen(js_name = instrumentOracleWork)]
pub fn instrument_oracle_work(file: &str, source: &str) -> Result<String, JsError> {
    if source.contains("__tenkeiGapEvaluation") {
        return Err(JsError::new("Reserved work counter name in source"));
    }
    let allocator = Allocator::default();
    let parsed = super::gaps::parse_source(&allocator, file, source, false)?;
    let mut sites = Sites::default();
    sites.visit_program(&parsed.program);
    sites.0.sort_by_key(|&(index, _)| index);
    Ok(insert(source, sites.0))
}

fn insert(source: &str, edits: impl IntoIterator<Item = (usize, impl AsRef<str>)>) -> String {
    replace(
        source,
        edits.into_iter().map(|(index, text)| (index..index, text)),
    )
}

fn replace(
    source: &str,
    edits: impl IntoIterator<Item = (Range<usize>, impl AsRef<str>)>,
) -> String {
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for (range, text) in edits {
        result.push_str(&source[cursor..range.start]);
        result.push_str(text.as_ref());
        cursor = range.end;
    }
    result.push_str(&source[cursor..]);
    result
}

/// One inserted text. At one index, what ends there comes before what starts
/// there, and an outer construct encloses an inner one.
struct Insertion {
    range: Range<usize>,
    /// The other end of the construct that the text opens or closes.
    other: usize,
    closes: bool,
    text: String,
}

#[derive(Serialize)]
struct Comparison {
    start: usize,
    /// Where the left operand ends.
    left: usize,
    end: usize,
}

#[derive(Default, Serialize)]
struct Reach {
    source: String,
    /// Code that runs only if the recorder saw its index. A site outside all
    /// of them runs when the module loads.
    regions: Vec<Range<usize>>,
    conditions: Vec<Range<usize>>,
    comparisons: Vec<Comparison>,
    #[serde(skip)]
    text: String,
    #[serde(skip)]
    insertions: Vec<Insertion>,
}

fn range(span: Span) -> Range<usize> {
    span.start as usize..span.end as usize
}

impl Reach {
    fn open(&mut self, index: usize, other: usize, text: String) {
        self.insertions.push(Insertion {
            range: index..index,
            other,
            closes: false,
            text,
        });
    }

    fn close(&mut self, span: &Range<usize>, text: &str) {
        self.insertions.push(Insertion {
            range: span.end..span.end,
            other: span.start,
            closes: true,
            text: text.to_owned(),
        });
    }

    fn region(&mut self, span: Range<usize>) -> String {
        self.regions.push(span);
        format!("globalThis.__tenkeiReach({})", self.regions.len() - 1)
    }

    /// An operand or branch that does not always run.
    fn expression(&mut self, span: Span) {
        let span = range(span);
        let call = self.region(span.clone());
        self.open(span.start, span.end, format!("({call},("));
        self.close(&span, "))");
    }

    /// Each statement can end the ones after it. A function declaration is
    /// callable before its statement runs.
    fn statements(&mut self, list: &[Statement<'_>]) {
        for statement in list {
            if !matches!(statement, Statement::FunctionDeclaration(_)) {
                let span = range(statement.span());
                let call = self.region(span.clone());
                self.open(span.start, span.end, format!(";{call};"));
            }
        }
    }

    /// The only statement of a branch or loop, without braces.
    fn nested(&mut self, statement: &Statement<'_>) {
        if !matches!(
            statement,
            Statement::BlockStatement(_) | Statement::FunctionDeclaration(_)
        ) {
            let span = range(statement.span());
            let call = self.region(span.clone());
            self.open(span.start, span.end, format!("{{{call};"));
            self.close(&span, "}");
        }
    }

    fn condition(&mut self, span: Span) {
        let span = range(span);
        let index = self.conditions.len();
        self.open(
            span.start,
            span.end,
            format!("globalThis.__tenkeiCondition({index},("),
        );
        self.close(&span, "))");
        self.conditions.push(span);
    }

    fn comparison(&mut self, node: &BinaryExpression<'_>) {
        let (span, left, right) = (
            range(node.span),
            range(node.left.span()),
            range(node.right.span()),
        );
        let index = self.comparisons.len();
        let op = node.operator.as_str();
        self.open(
            span.start,
            span.end,
            format!("globalThis.__tenkeiCompare({index},\"{op}\",("),
        );
        // Keep the lines of a stack trace.
        let lines = "\n".repeat(self.text[left.end..right.start].matches('\n').count());
        self.insertions.push(Insertion {
            range: left.end..right.start,
            other: right.end,
            closes: false,
            text: format!("),{lines}("),
        });
        self.close(&span, "))");
        self.comparisons.push(Comparison {
            start: span.start,
            left: left.end,
            end: span.end,
        });
    }

    fn finish(mut self) -> Self {
        // Nodes come from the outside in, so of two constructs with the same
        // bytes the first is the outer one.
        let mut order: Vec<_> = std::mem::take(&mut self.insertions)
            .into_iter()
            .enumerate()
            .collect();
        order.sort_by_key(|(i, edit)| {
            let inner_first = (Reverse(edit.other), Reverse(*i));
            let outer_first = (Reverse(edit.other), *i);
            (
                edit.range.start,
                !edit.closes,
                edit.closes.then_some(inner_first),
                outer_first,
            )
        });
        self.source = replace(
            &self.text,
            order.into_iter().map(|(_, edit)| (edit.range, edit.text)),
        );
        self.source.push_str("\n;globalThis.__tenkeiReach(-1);");
        self
    }
}

impl<'a> VisitJs<'a> for Reach {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::FunctionBody(body) => {
                let span = range(body.span);
                // A statement before a directive would turn the directive off.
                let entry = body
                    .directives
                    .last()
                    .map_or(span.start + 1, |last| last.span.end as usize);
                let call = self.region(span.clone());
                self.open(entry, span.end, format!(";{call};"));
                self.statements(&body.statements);
            }
            AstKind::BlockStatement(node) => self.statements(&node.body),
            AstKind::StaticBlock(node) => self.statements(&node.body),
            AstKind::SwitchCase(node) => self.statements(&node.consequent),
            AstKind::ArrowFunctionExpression(node) => {
                if let Some(body) = node.get_expression() {
                    self.expression(body.span());
                }
            }
            AstKind::IfStatement(node) => {
                self.condition(node.test.span());
                self.nested(&node.consequent);
                if let Some(other) = &node.alternate {
                    self.nested(other);
                }
            }
            AstKind::ConditionalExpression(node) => {
                self.condition(node.test.span());
                self.expression(node.consequent.span());
                self.expression(node.alternate.span());
            }
            AstKind::LogicalExpression(node) => self.expression(node.right.span()),
            AstKind::BinaryExpression(node)
                if matches!(
                    node.operator.as_str(),
                    "===" | "!==" | "<" | "<=" | ">" | ">="
                ) =>
            {
                self.comparison(node)
            }
            AstKind::ForStatement(node) => self.nested(&node.body),
            AstKind::ForInStatement(node) => self.nested(&node.body),
            AstKind::ForOfStatement(node) => self.nested(&node.body),
            AstKind::WhileStatement(node) => self.nested(&node.body),
            _ => {}
        }
    }
}

/// Report what a run reaches, so that a mutant that no run reaches needs no
/// further run, and a mutant that survives has an explanation. The module calls
/// `__tenkeiReach` with the index of each region that it enters, and with -1
/// when it ends. `__tenkeiCondition` returns the value of a condition, and
/// `__tenkeiCompare` the result of a comparison. Each call throws where the
/// recorder is missing, such as in another realm. The run then fails, and a
/// failed run shows nothing about reach.
#[wasm_bindgen(js_name = instrumentOracleReach)]
pub fn instrument_oracle_reach(file: &str, source: &str) -> Result<String, JsError> {
    let allocator = Allocator::default();
    let parsed = super::gaps::parse_source(&allocator, file, source, false)?;
    let mut reach = Reach {
        text: source.to_owned(),
        ..Default::default()
    };
    reach.visit_program(&parsed.program);
    Ok(serde_json::to_string(&reach.finish())?)
}
