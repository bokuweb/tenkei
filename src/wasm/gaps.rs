mod declarations;
mod keys;
mod redundant;

pub(super) use declarations::line_of;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Argument, ChainElement, Expression},
};
use oxc_ast_visit::VisitJs;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
struct Edit<'s> {
    start: u32,
    end: u32,
    line: usize,
    operator: &'static str,
    original: &'s str,
    replacement: String,
    #[serde(rename = "oracleKey", skip_serializing_if = "Option::is_none")]
    oracle_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'static str>,
}

#[derive(Serialize)]
struct Analysis<'s> {
    #[serde(skip)]
    keys: keys::Keys<'s>,
    edits: Vec<Edit<'s>>,
    extra: Vec<Edit<'s>>,
    units: Vec<keys::Unit>,
    issues: Vec<String>,
    #[serde(skip)]
    source: &'s str,
    #[serde(skip)]
    lines: Vec<usize>,
    #[serde(skip)]
    models: Vec<Span>,
    #[serde(skip)]
    probes: Vec<Span>,
    #[serde(skip)]
    locals: redundant::Locals<'s>,
    /// What the text shows about the next edits.
    #[serde(skip)]
    note: Option<&'static str>,
}

fn call_key(expr: &Expression<'_>) -> Option<&'static str> {
    let call = match expr {
        Expression::CallExpression(call) => !call.callee.is_super(),
        Expression::ChainExpression(chain) => {
            matches!(chain.expression, ChainElement::CallExpression(_))
        }
        _ => false,
    };
    call.then_some("value-undefined")
}

impl<'s> Analysis<'s> {
    fn line(&self, span: Span) -> usize {
        self.lines.partition_point(|&pos| pos < span.start as usize) + 1
    }

    fn edit(&mut self, span: Span, operator: &'static str, replacement: impl Into<String>) {
        self.emit(span, operator, replacement, None);
    }

    fn emit(
        &mut self,
        span: Span,
        operator: &'static str,
        replacement: impl Into<String>,
        key: Option<&str>,
    ) {
        if let Some(edit) = self.make_edit(span, operator, replacement.into(), key) {
            self.edits.push(edit);
        }
    }

    // Keep the original edit sequence intact for saved Tenkei ids and hashes.
    fn extra(&mut self, span: Span, op: &'static str, replacement: impl Into<String>) {
        if self.keys.normalize.is_some()
            && let Some(edit) = self.make_edit(span, op, replacement.into(), Some(op))
            && edit.oracle_key.is_some()
        {
            self.extra.push(edit);
        }
    }

    fn make_edit(
        &mut self,
        span: Span,
        operator: &'static str,
        replacement: String,
        key: Option<&str>,
    ) -> Option<Edit<'s>> {
        let original = span.source_text(self.source);
        if original == replacement {
            return None;
        }
        let oracle_key = key.and_then(|op| self.keys.key(self.source, op));
        Some(Edit {
            start: span.start,
            end: span.end,
            line: self.line(span),
            operator,
            original,
            replacement,
            oracle_key,
            note: self.note,
        })
    }

    fn chain(&mut self, span: Span, object: &Expression<'_>, computed: bool) {
        let tokens = self.keys.tokens;
        let after = tokens.partition_point(|token| token.start() < object.span().end);
        if let Some(token) = tokens.get(after)
            && token.span().source_text(self.source) == "?."
        {
            let mut changed = span.source_text(self.source).to_owned();
            let at = (token.start() - span.start) as usize;
            let replacement = if computed {
                ""
            } else if object.is_number_literal() {
                // The dot in 1.toString() would be part of a decimal literal.
                " ."
            } else {
                "."
            };
            changed.replace_range(at..at + 2, replacement);
            self.extra(span, "optional-chain", changed);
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
        let shared = match (op, self.keys.path.last()) {
            ("===" | "!==" | "<" | "<=" | ">" | ">=" | "&&" | "||" | "??", _) => {
                Some("binary-swap")
            }
            ("+" | "-", Some(AstKind::BinaryExpression(node)))
                if matches!(node.left, Expression::NumericLiteral(_))
                    || matches!(node.right, Expression::NumericLiteral(_)) =>
            {
                Some("arithmetic-swap")
            }
            _ => None,
        };
        for (index, change) in changes.iter().enumerate() {
            let a = left.source_text(self.source);
            let b = right.source_text(self.source);
            self.note = redundant::binary(&self.keys.path, &self.locals, self.source, index == 0);
            self.emit(
                span,
                "binary",
                format!("(({a}) {change} ({b}))"),
                if index == 0 { shared } else { None },
            );
            self.note = None;
        }
    }

    fn condition(&mut self, test: &Expression<'_>) {
        let span = test.span();
        let note =
            |value| redundant::condition(&self.keys.path, &self.locals, self.source, test, value);
        let notes = [note(true), note(false)];
        if !matches!(test, Expression::BooleanLiteral(_)) {
            self.note = notes[0];
            self.edit(span, "condition", "true");
            self.note = notes[1];
            self.edit(span, "condition", "false");
        }
        if self.keys.normalize.is_some()
            && matches!(self.keys.path.last(), Some(AstKind::IfStatement(_)))
        {
            // Oracles forces the branch after evaluating the condition once.
            let expr = span.source_text(self.source);
            self.note = notes[0];
            self.extra(span, "if-true", format!("(void ({expr}), true)"));
            self.note = notes[1];
            self.extra(span, "if-false", format!("(void ({expr}), false)"));
        }
        self.note = None;
    }
}

impl<'a> VisitJs<'a> for Analysis<'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.keys.path.push(kind);
        self.locals.enter(kind, self.source);
        self.units.extend(self.keys.unit(self.source));
        match kind {
            AstKind::MethodDefinition(method) => self.keys.guard_constructor(method),
            AstKind::ForStatement(node) => {
                if let Some(test) = &node.test {
                    self.extra(test.span(), "loop-false", "(false)");
                }
            }
            AstKind::WhileStatement(node) => self.extra(node.test.span(), "loop-false", "(false)"),
            AstKind::DoWhileStatement(node) => {
                self.extra(node.test.span(), "loop-false", "(false)")
            }
            AstKind::ComputedMemberExpression(node) if node.optional => {
                self.chain(node.span, &node.object, true)
            }
            AstKind::StaticMemberExpression(node) if node.optional => {
                self.chain(node.span, &node.object, false)
            }
            AstKind::IfStatement(node) => self.condition(&node.test),
            AstKind::ConditionalExpression(node) => self.condition(&node.test),
            AstKind::BooleanLiteral(node) => self.emit(
                node.span,
                "boolean",
                (!node.value).to_string(),
                Some("bool-flip"),
            ),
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
                self.emit(
                    node.span,
                    "negation",
                    format!("({})", node.argument.span().source_text(self.source)),
                    Some("drop-not"),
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
                    // The old edit drops all effects. Preserve its id and give
                    // effectful returns a separate site that evaluates the value.
                    let literal = expr.is_literal();
                    self.emit(
                        expr.span(),
                        "return-undefined",
                        "undefined",
                        if literal {
                            Some("return-undefined")
                        } else {
                            call_key(expr)
                        },
                    );
                    let inner = expr.get_inner_expression();
                    if self.keys.normalize.is_some()
                        && !literal
                        && !inner.is_undefined()
                        && !matches!(inner, Expression::UnaryExpression(u) if u.operator.as_str() == "void")
                    {
                        self.extra(
                            expr.span(),
                            "return-undefined",
                            format!("void ({})", expr.span().source_text(self.source)),
                        );
                    }
                }
            }
            AstKind::ArrowFunctionExpression(node) => {
                if let Some(expr) = node.get_expression() {
                    self.emit(expr.span(), "return-undefined", "undefined", call_key(expr));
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
                if call_key(&node.expression).is_some() {
                    self.emit(node.span, "delete-call", ";", Some("delete-call"));
                }
            }
            AstKind::ObjectProperty(node) => {
                self.emit(
                    node.span,
                    "field-drop",
                    "...{}",
                    (node.key.is_computed() || !node.key.is_specific_static_name("__proto__"))
                        .then_some("field-drop"),
                );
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
                    let parent = self.keys.path.iter().rev().nth(1);
                    let receiver = match parent {
                        Some(AstKind::CallExpression(p)) => p.callee.span() == node.span,
                        Some(AstKind::StaticMemberExpression(p)) => p.object.span() == node.span,
                        Some(AstKind::ComputedMemberExpression(p)) => p.object.span() == node.span,
                        _ => false,
                    };
                    self.emit(
                        node.span,
                        "value-undefined",
                        "undefined",
                        (!receiver).then_some("value-undefined"),
                    );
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
        self.keys.path.pop();
        self.locals.leave(kind);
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

pub(super) fn parse_source<'a>(
    allocator: &'a Allocator,
    file: &str,
    source: &'a str,
    tokens: bool,
) -> Result<oxc_parser::ParserReturn<'a>, JsError> {
    let kind = SourceType::from_path(file)?;
    let parse = |kind| {
        let parser = Parser::new(allocator, source, kind);
        if tokens {
            parser
                .with_config(oxc_parser::config::TokensParserConfig)
                .parse()
        } else {
            parser.parse()
        }
    };
    let parsed = parse(kind);
    if let Some(error) = parsed.diagnostics.first() {
        // Some packages ship JSX in .js. Keep the original file name in
        // mutation keys and preserve the JS diagnostic if both parses fail.
        if kind.is_javascript() && !kind.is_jsx() && source.contains('<') {
            let jsx = parse(kind.with_jsx(true));
            if jsx.diagnostics.is_empty() {
                return Ok(jsx);
            }
        }
        return Err(JsError::new(&format!("{file}: {error}")));
    }
    Ok(parsed)
}

#[wasm_bindgen(js_name = analyzeOracleSource)]
pub fn analyze_oracle_source(
    file: &str,
    source: &str,
    normalize: Option<js_sys::Function>,
) -> Result<String, JsError> {
    let allocator = Allocator::default();
    let parsed = parse_source(&allocator, file, source, true)?;
    let mut analysis = Analysis {
        keys: keys::Keys {
            path: Vec::new(),
            file,
            tokens: &parsed.tokens,
            normalize,
            super_until: 0,
            anchors: Default::default(),
            index: Default::default(),
        },
        source,
        lines: source.match_indices('\n').map(|(i, _)| i).collect(),
        models: Vec::new(),
        probes: Vec::new(),
        locals: Default::default(),
        note: None,
        edits: Vec::new(),
        extra: Vec::new(),
        units: Vec::new(),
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

#[wasm_bindgen(js_name = judgeOracleMutation)]
pub fn judge_oracle_mutation(runs: &str) -> Result<String, JsError> {
    Ok(crate::mutation::judge_oracle_runs(runs)?)
}

#[wasm_bindgen]
#[derive(Default)]
pub struct OracleSurvey(crate::mutation::OracleSurvey);

#[wasm_bindgen]
impl OracleSurvey {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn shuffle(&mut self, indices: &mut [u32]) {
        self.0.shuffle(indices);
    }
}
