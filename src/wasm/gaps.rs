use std::collections::BTreeSet;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Argument, ChainElement, Expression},
};
use oxc_ast_visit::VisitJs;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
struct Edit<'s> {
    start: u32,
    end: u32,
    line: usize,
    operator: &'static str,
    original: &'s str,
    replacement: String,
}

#[derive(Serialize)]
struct Analysis<'s> {
    edits: Vec<Edit<'s>>,
    issues: Vec<String>,
    #[serde(skip)]
    source: &'s str,
    #[serde(skip)]
    lines: Vec<usize>,
    #[serde(skip)]
    models: Vec<Span>,
    #[serde(skip)]
    probes: Vec<Span>,
}

impl Analysis<'_> {
    fn line(&self, span: Span) -> usize {
        self.lines.partition_point(|&pos| pos < span.start as usize) + 1
    }

    fn edit(&mut self, span: Span, operator: &'static str, replacement: impl Into<String>) {
        let original = span.source_text(self.source);
        let replacement = replacement.into();
        if original != replacement {
            self.edits.push(Edit {
                start: span.start,
                end: span.end,
                line: self.line(span),
                operator,
                original,
                replacement,
            });
        }
    }

    fn issue(&mut self, span: Span, message: &str) {
        self.issues.push(format!("{}: {message}", self.line(span)));
    }

    fn binary(&mut self, span: Span, left: Span, op: &str, right: Span) {
        let changes: &[&str] = match op {
            "===" => &["!=="],
            "!==" => &["==="],
            "==" => &["!="],
            "!=" => &["=="],
            "<" => &["<=", ">="],
            "<=" => &["<", ">"],
            ">" => &[">=", "<="],
            ">=" => &[">", "<"],
            "&&" => &["||"],
            "||" | "??" => &["&&"],
            "+" => &["-"],
            "-" => &["+"],
            "*" => &["/"],
            "/" => &["*"],
            "%" => &["*"],
            _ => return,
        };
        for change in changes {
            let a = left.source_text(self.source);
            let b = right.source_text(self.source);
            self.edit(span, "binary", format!("(({a}) {change} ({b}))"));
        }
    }

    fn condition(&mut self, test: &Expression<'_>) {
        if !matches!(test, Expression::BooleanLiteral(_)) {
            self.edit(test.span(), "condition", "true");
            self.edit(test.span(), "condition", "false");
        }
    }
}

impl<'a> VisitJs<'a> for Analysis<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::IfStatement(node) => self.condition(&node.test),
            AstKind::ConditionalExpression(node) => self.condition(&node.test),
            AstKind::BooleanLiteral(node) => {
                self.edit(node.span, "boolean", (!node.value).to_string())
            }
            AstKind::BinaryExpression(node) => self.binary(
                node.span,
                node.left.span(),
                node.operator.as_str(),
                node.right.span(),
            ),
            AstKind::LogicalExpression(node)
                if node.operator.as_str() == "&&"
                    && node.left.span().source_text(self.source) == "probing"
                    && node
                        .right
                        .span()
                        .source_text(self.source)
                        .contains("__oracleProbe") =>
            {
                self.probes.push(node.right.span());
            }
            AstKind::LogicalExpression(node) => self.binary(
                node.span,
                node.left.span(),
                node.operator.as_str(),
                node.right.span(),
            ),
            AstKind::UnaryExpression(node) if node.operator.as_str() == "!" => {
                self.edit(
                    node.span,
                    "negation",
                    format!("({})", node.argument.span().source_text(self.source)),
                );
            }
            AstKind::UpdateExpression(node) => {
                let op = if node.operator.as_str() == "++" {
                    "--"
                } else {
                    "++"
                };
                let name = node.argument.span().source_text(self.source);
                self.edit(
                    node.span,
                    "update",
                    if node.prefix {
                        format!("{op}{name}")
                    } else {
                        format!("{name}{op}")
                    },
                );
            }
            AstKind::ReturnStatement(node) => {
                if let Some(expr) = &node.argument {
                    self.edit(expr.span(), "return-undefined", "undefined");
                }
            }
            AstKind::ArrowFunctionExpression(node) => {
                if let Some(expr) = node.get_expression() {
                    self.edit(expr.span(), "return-undefined", "undefined");
                }
            }
            AstKind::ObjectMethodProperty(node) => {
                if matches!(
                    node.key.static_name().as_ref().and_then(|key| key.as_str()),
                    Some("model" | "check" | "reached" | "predict")
                ) {
                    self.models.push(node.span);
                }
            }
            AstKind::ExpressionStatement(node) => {
                let call = match &node.expression {
                    Expression::CallExpression(call) => {
                        !matches!(call.callee, Expression::Super(_))
                    }
                    Expression::ChainExpression(chain) => {
                        matches!(chain.expression, ChainElement::CallExpression(_))
                    }
                    _ => false,
                };
                if call {
                    self.edit(node.span, "delete-call", ";");
                }
            }
            AstKind::ObjectProperty(node) => {
                self.edit(node.span, "field-drop", "...{}");
                let value = node.value.span().source_text(self.source);
                match node.key.static_name().as_ref().and_then(|key| key.as_str()) {
                    Some("seed") if value == "undefined" => {
                        self.issue(node.span, "undefined seed prevents replay")
                    }
                    Some("model" | "check" | "reached" | "predict" | "seed" | "fixedSeeds") => {
                        self.models.push(node.span)
                    }
                    Some("runs") if value == "0" => self.issue(
                        node.span,
                        "generated histories must have a positive run count",
                    ),
                    _ => {}
                }
            }
            AstKind::NewExpression(node)
                if !self.models.is_empty()
                    && node.arguments.is_empty()
                    && node.callee.span().source_text(self.source) == "Date" =>
            {
                self.issue(node.span, "model or check depends on the system clock");
            }
            AstKind::CallExpression(node) => {
                if !matches!(node.callee, Expression::Super(_))
                    && !self.edits.last().is_some_and(|edit| {
                        edit.start == node.span.start
                            && (edit.operator == "delete-call"
                                || edit.end == node.span.end && edit.replacement == "undefined")
                    })
                {
                    self.edit(node.span, "value-undefined", "undefined");
                }
                let callee = node.callee.span().source_text(self.source);
                match callee {
                    "test.skip" | "test.only" | "test.todo" | "it.skip" | "it.only" | "it.todo"
                    | "describe.only" | "describe.skip" | "ctx.skip" | "t.skip" | "xit"
                    | "xtest" | "fit" => {
                        self.issue(node.span, "disabled or focused test");
                    }
                    "it" | "test" => {
                        for arg in &node.arguments {
                            if let Argument::ObjectExpression(options) = arg {
                                for item in &options.properties {
                                    if let oxc_ast::ast::ObjectPropertyKind::ObjectProperty(prop) =
                                        item
                                        && matches!(
                                            prop.key
                                                .static_name()
                                                .as_ref()
                                                .and_then(|key| key.as_str()),
                                            Some("skip" | "only" | "todo")
                                        )
                                        && prop.value.span().source_text(self.source) != "false"
                                    {
                                        self.issue(prop.span, "disabled or focused test");
                                    }
                                }
                            }
                        }
                        if let Some(Argument::ArrowFunctionExpression(body)) = node.arguments.last()
                            && body
                                .body
                                .span()
                                .source_text(self.source)
                                .split_whitespace()
                                .collect::<String>()
                                == "{}"
                        {
                            self.issue(node.span, "empty test");
                        }
                    }
                    "fc.assert" | "fc.check" | "test.prop" | "it.prop" => self.issue(
                        node.span,
                        "register generated histories with oracleProperty",
                    ),
                    "oracleFixedSeed" => {
                        if node
                            .arguments
                            .first()
                            .is_none_or(|seed| seed.span().source_text(self.source) == "undefined")
                        {
                            self.issue(node.span, "missing seed prevents replay");
                        }
                        self.models.push(node.span);
                    }
                    "Date"
                    | "Date.now"
                    | "performance.now"
                    | "Math.random"
                    | "crypto.randomUUID"
                    | "crypto.getRandomValues"
                    | "setInterval"
                    | "setImmediate"
                    | "setTimeout"
                        if !self.models.is_empty() =>
                    {
                        self.issue(
                            node.span,
                            "model, check or seed depends on ambient time or randomness",
                        );
                    }
                    _ if callee.ends_with(".__oracleProbe") => {
                        let literal = matches!(node.arguments.first(), Some(Argument::StringLiteral(name))
                            if name.value.as_str().is_some_and(|name| name.split_once('#')
                                .is_some_and(|(package, name)| !package.is_empty() && !name.is_empty())));
                        if !node.optional
                            || node.arguments.len() != 2
                            || !literal
                            || !self
                                .probes
                                .iter()
                                .any(|guard| guard.contains_inclusive(node.span))
                        {
                            self.issue(node.span, "expected probing && globalThis.__oracleProbe?.('package#name', condition)");
                        }
                    }
                    _ => {}
                }
            }
            AstKind::StaticMemberExpression(node)
                if !self.models.is_empty()
                    && node.span.source_text(self.source) == "process.env" =>
            {
                self.issue(node.span, "model or check depends on process.env");
            }
            _ => {}
        }
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        if matches!(
            kind,
            AstKind::ObjectProperty(_)
                | AstKind::ObjectMethodProperty(_)
                | AstKind::CallExpression(_)
        ) && self.models.last() == Some(&kind.span())
        {
            self.models.pop();
        }
    }
}

#[wasm_bindgen(js_name = analyzeOracleSource)]
pub fn analyze_oracle_source(file: &str, source: &str) -> Result<String, JsError> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::from_path(file)?).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(JsError::new(&format!("{file}: {error}")));
    }
    let mut analysis = Analysis {
        source,
        lines: source.match_indices('\n').map(|(i, _)| i).collect(),
        models: Vec::new(),
        probes: Vec::new(),
        edits: Vec::new(),
        issues: Vec::new(),
    };
    for comment in &parsed.program.comments {
        let text = comment.content_span().source_text(source).trim();
        if text.starts_with("eslint-disable")
            && (text.contains("oracle/") || text.split_whitespace().count() == 1)
        {
            analysis.issue(comment.span, "oracle checks cannot be disabled inline");
        }
    }
    analysis.visit_program(&parsed.program);
    Ok(serde_json::to_string(&analysis)?)
}

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Witness {
    file: String,
    id: String,
    law: String,
    seed: i64,
    path: String,
    unit: Option<String>,
    checkpoint: String,
    difference: String,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Run {
    passed: bool,
    timeout: bool,
    loaded: bool,
    failures: BTreeSet<Witness>,
}

#[derive(Serialize)]
struct Judgment {
    outcome: &'static str,
    laws: BTreeSet<String>,
    evidence: BTreeSet<Witness>,
}

#[wasm_bindgen(js_name = judgeOracleMutation)]
pub fn judge_oracle_mutation(runs: &str) -> Result<String, JsError> {
    let [first, repeat]: [Run; 2] = serde_json::from_str(runs)?;
    let outcome = if first.timeout || repeat.timeout {
        "timeout"
    } else if first != repeat {
        "nondeterministic"
    } else if !first.loaded {
        "unreached"
    } else if first.passed && first.failures.is_empty() {
        "survived"
    } else if !first.passed && !first.failures.is_empty() {
        "killed"
    } else {
        "invalid"
    };
    let evidence = if outcome == "killed" {
        first.failures
    } else {
        BTreeSet::new()
    };
    let laws = evidence.iter().map(|failure| failure.law.clone()).collect();
    Ok(serde_json::to_string(&Judgment {
        outcome,
        laws,
        evidence,
    })?)
}
