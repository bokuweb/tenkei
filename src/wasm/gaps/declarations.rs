//! Oracle files and their `owns` lists, read from a test file's text and never run.
//!
//! A file is an oracle file when it calls `oracleProperty`, or passes an object with an
//! `owns` property to a call outside an assertion's arguments. Values are read through
//! parentheses, type wrappers and `const` bindings in block scope. `var` in a nested block,
//! enums, namespaces, import aliases and function or class expression names bind nothing.

use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpression, ArrayExpressionElement, BindingPattern, ChainElement, Comment,
        Declaration, ExportDefaultDeclarationKind, Expression, ForStatementInit, ForStatementLeft,
        FormalParameters, ImportDeclarationSpecifier, ObjectExpression, ObjectPropertyKind,
        Program, PropertyKey, Statement, VariableDeclaration, VariableDeclarationKind,
        VariableDeclarator,
    },
};
use oxc_ast_visit::VisitJs;
use oxc_span::{GetSpan, Span};
use serde::Serialize;
use wasm_bindgen::prelude::*;

const LIST_PROBLEM: &str =
    "its owns list is not a literal list, so the gap report cannot read what it owns";

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum List {
    Named,
    Empty,
    Missing,
    Unknown,
}

#[derive(Serialize)]
struct Call {
    start: u32,
    end: u32,
    list: List,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Declarations {
    oracle_file: bool,
    entries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    calls: Vec<Call>,
}

/// A name a scope binds: the declarator of a `const` with a value, or nothing readable.
type Binding<'a> = Option<&'a VariableDeclarator<'a>>;

struct Scope<'a> {
    /// References before this offset are outside the scope, as a switch's discriminant is.
    from: u32,
    names: HashMap<&'a str, Binding<'a>>,
}

struct Site<'a> {
    span: Span,
    property: bool,
    compared: bool,
    arguments: Vec<Option<&'a Expression<'a>>>,
}

struct Walk<'a> {
    assertions: HashSet<&'a str>,
    scopes: Vec<Option<Scope<'a>>>,
    /// The `const` each identifier reference names, by the reference's offset.
    constants: HashMap<u32, &'a VariableDeclarator<'a>>,
    calls: Vec<Site<'a>>,
    compared: Vec<bool>,
}

fn declare<'a>(names: &mut HashMap<&'a str, Binding<'a>>, list: &'a VariableDeclaration<'a>) {
    let constant = matches!(
        list.kind,
        VariableDeclarationKind::Const | VariableDeclarationKind::AwaitUsing
    );
    for declarator in &list.declarations {
        let value = (constant
            && declarator.init.is_some()
            && matches!(declarator.id, BindingPattern::BindingIdentifier(_)))
        .then_some(declarator);
        for id in declarator.id.get_binding_identifiers() {
            names.entry(id.name.as_str()).or_insert(value);
        }
    }
}

fn declare_statements<'a>(
    names: &mut HashMap<&'a str, Binding<'a>>,
    statements: &'a [Statement<'a>],
) {
    for statement in statements {
        let function_or_class = match statement {
            Statement::VariableDeclaration(list) => {
                declare(names, list);
                None
            }
            Statement::FunctionDeclaration(node) => node.id.as_ref(),
            Statement::ClassDeclaration(node) => node.id.as_ref(),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(list) => {
                    declare(names, list);
                    None
                }
                Declaration::FunctionDeclaration(node) => node.id.as_ref(),
                Declaration::ClassDeclaration(node) => node.id.as_ref(),
                _ => None,
            },
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(node) => node.id.as_ref(),
                ExportDefaultDeclarationKind::ClassDeclaration(node) => node.id.as_ref(),
                _ => None,
            },
            _ => None,
        };
        if let Some(id) = function_or_class {
            names.entry(id.name.as_str()).or_insert(None);
        }
    }
}

fn declare_parameters<'a>(
    names: &mut HashMap<&'a str, Binding<'a>>,
    params: &'a FormalParameters<'a>,
) {
    let patterns = params.items.iter().map(|item| &item.pattern);
    let rest = params.rest.iter().map(|rest| &rest.rest.argument);
    for id in patterns
        .chain(rest)
        .flat_map(|p| p.get_binding_identifiers())
    {
        names.insert(id.name.as_str(), None);
    }
}

/// The names the file gives the assertion libraries and Node's `assert` bindings.
fn assertion_names<'a>(program: &'a Program<'a>) -> HashSet<&'a str> {
    const LIBRARIES: [&str; 5] = ["assert", "assertType", "chai", "expect", "expectTypeOf"];
    let mut names = HashSet::from(LIBRARIES);
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        let node = [
            "assert",
            "assert/strict",
            "node:assert",
            "node:assert/strict",
        ]
        .iter()
        .any(|module| import.source.value == *module);
        for specifier in import.specifiers.iter().flatten() {
            let imported = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named) => {
                    LIBRARIES.contains(&named.imported.name().as_str())
                }
                _ => false,
            };
            if node || imported {
                names.insert(specifier.local().name.as_str());
            }
        }
    }
    names
}

fn is_assertion(callee: &Expression<'_>, names: &HashSet<&str>) -> bool {
    let mut callee = callee;
    loop {
        callee = match callee {
            Expression::StaticMemberExpression(node) => &node.object,
            Expression::ComputedMemberExpression(node) => &node.object,
            Expression::PrivateFieldExpression(node) => &node.object,
            Expression::CallExpression(node) => &node.callee,
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(node) => &node.object,
                ChainElement::ComputedMemberExpression(node) => &node.object,
                ChainElement::PrivateFieldExpression(node) => &node.object,
                ChainElement::CallExpression(node) => &node.callee,
                ChainElement::TSNonNullExpression(_) => return false,
            },
            Expression::Identifier(id) => return names.contains(id.name.as_str()),
            _ => return false,
        };
    }
}

impl<'a> Walk<'a> {
    fn call(&mut self, span: Span, property: bool, arguments: Vec<Option<&'a Expression<'a>>>) {
        let compared = self.compared.last() == Some(&true);
        self.calls.push(Site {
            span,
            property,
            compared,
            arguments,
        });
    }
}

impl<'a> VisitJs<'a> for Walk<'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        let mut names = HashMap::new();
        let mut from = 0;
        let scoped = match kind {
            AstKind::Program(node) => {
                declare_statements(&mut names, &node.body);
                true
            }
            AstKind::BlockStatement(node) => {
                declare_statements(&mut names, &node.body);
                true
            }
            AstKind::FunctionBody(node) => {
                declare_statements(&mut names, &node.statements);
                true
            }
            AstKind::StaticBlock(node) => {
                declare_statements(&mut names, &node.body);
                true
            }
            AstKind::SwitchStatement(node) => {
                from = node.discriminant.span().end;
                for case in &node.cases {
                    declare_statements(&mut names, &case.consequent);
                }
                true
            }
            AstKind::Function(node) => {
                declare_parameters(&mut names, &node.params);
                true
            }
            AstKind::ArrowFunctionExpression(node) => {
                declare_parameters(&mut names, &node.params);
                true
            }
            AstKind::ForStatement(node) => {
                if let Some(ForStatementInit::VariableDeclaration(list)) = &node.init {
                    declare(&mut names, list);
                }
                true
            }
            AstKind::ForInStatement(node) => {
                if let ForStatementLeft::VariableDeclaration(list) = &node.left {
                    declare(&mut names, list);
                }
                true
            }
            AstKind::ForOfStatement(node) => {
                if let ForStatementLeft::VariableDeclaration(list) = &node.left {
                    declare(&mut names, list);
                }
                true
            }
            AstKind::CatchClause(node) => {
                if let Some(param) = &node.param {
                    for id in param.pattern.get_binding_identifiers() {
                        names.insert(id.name.as_str(), None);
                    }
                }
                true
            }
            AstKind::IdentifierReference(node) => {
                let start = node.span.start;
                let bound = self
                    .scopes
                    .iter()
                    .rev()
                    .flatten()
                    .filter(|scope| start >= scope.from)
                    .find_map(|scope| scope.names.get(node.name.as_str()));
                if let Some(Some(declarator)) = bound {
                    self.constants.insert(start, declarator);
                }
                false
            }
            _ => false,
        };
        self.scopes.push(scoped.then_some(Scope { from, names }));

        let mut compared = self.compared.last() == Some(&true);
        match kind {
            AstKind::CallExpression(node) => {
                compared |= is_assertion(&node.callee, &self.assertions);
                self.compared.push(compared);
                let property = matches!(&node.callee, Expression::Identifier(id) if id.name == "oracleProperty");
                let arguments = node.arguments.iter().map(Argument::as_expression).collect();
                self.call(node.span, property, arguments);
                return;
            }
            AstKind::ImportExpression(node) => {
                let arguments = std::iter::once(&node.source)
                    .chain(node.options.iter())
                    .map(Some)
                    .collect();
                self.compared.push(compared);
                self.call(node.span, false, arguments);
                return;
            }
            _ => {}
        }
        self.compared.push(compared);
    }

    fn leave_node(&mut self, _: AstKind<'a>) {
        self.scopes.pop();
        self.compared.pop();
    }
}

/// The constants followed to reach a value. One already on the path is not followed again.
type Path = Vec<u32>;

struct Owned<'a> {
    /// A method or accessor has no value to read.
    value: Option<&'a Expression<'a>>,
    path: Path,
}

#[derive(Default)]
struct Found<'a> {
    owns: Vec<Owned<'a>>,
    seen: HashSet<u32>,
    opaque: bool,
}

enum Key {
    Owns,
    Other,
    Unknown,
}

struct Reader<'a> {
    source: &'a str,
    constants: HashMap<u32, &'a VariableDeclarator<'a>>,
}

impl<'a> Reader<'a> {
    fn value(&self, mut node: &'a Expression<'a>, mut path: Path) -> (&'a Expression<'a>, Path) {
        loop {
            node = match node {
                Expression::ParenthesizedExpression(inner) => &inner.expression,
                Expression::TSAsExpression(inner) => &inner.expression,
                Expression::TSSatisfiesExpression(inner) => &inner.expression,
                Expression::TSNonNullExpression(inner) => &inner.expression,
                Expression::TSTypeAssertion(inner) => &inner.expression,
                Expression::Identifier(id) => match self.constants.get(&id.span.start) {
                    Some(&declarator) if !path.contains(&declarator.span.start) => {
                        let Some(init) = &declarator.init else {
                            return (node, path);
                        };
                        path.push(declarator.span.start);
                        init
                    }
                    _ => return (node, path),
                },
                _ => return (node, path),
            };
        }
    }

    fn key(&self, key: &'a PropertyKey<'a>, path: &Path) -> Key {
        let owns = |is| if is { Key::Owns } else { Key::Other };
        match key {
            PropertyKey::StaticIdentifier(id) => return owns(id.name == "owns"),
            PropertyKey::StaticStringLiteral(text) => return owns(text.value == "owns"),
            PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_)
            | PropertyKey::PrivateIdentifier(_) => return Key::Other,
            _ => {}
        }
        let Some(expression) = key.as_expression() else {
            return Key::Unknown;
        };
        match self.value(expression, path.clone()).0 {
            Expression::StringLiteral(text) => owns(text.value == "owns"),
            Expression::TemplateLiteral(node) if node.expressions.is_empty() => owns(
                node.quasis[0]
                    .value
                    .cooked
                    .is_some_and(|text| text == "owns"),
            ),
            Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_) => Key::Other,
            _ => Key::Unknown,
        }
    }

    fn owns(&self, object: &'a ObjectExpression<'a>, path: &Path, found: &mut Found<'a>) {
        found.seen.insert(object.span.start);
        for property in &object.properties {
            match property {
                ObjectPropertyKind::SpreadProperty(spread) => {
                    match self.value(&spread.argument, path.clone()) {
                        (Expression::ObjectExpression(inner), path) => {
                            if !found.seen.contains(&inner.span.start) {
                                self.owns(inner, &path, found);
                            }
                        }
                        _ => found.opaque = true,
                    }
                }
                ObjectPropertyKind::ObjectProperty(property) => {
                    self.property(&property.key, Some(&property.value), path, found)
                }
                ObjectPropertyKind::MethodProperty(method) => {
                    self.property(&method.key, None, path, found)
                }
            }
        }
    }

    fn property(
        &self,
        key: &'a PropertyKey<'a>,
        value: Option<&'a Expression<'a>>,
        path: &Path,
        found: &mut Found<'a>,
    ) {
        match self.key(key, path) {
            Key::Owns => found.owns.push(Owned {
                value,
                path: path.clone(),
            }),
            Key::Unknown => found.opaque = true,
            Key::Other => {}
        }
    }

    /// Whether the list reads as a list with no entries. A value that is no list is not empty.
    fn list(&self, expression: &'a Expression<'a>, path: &Path, into: &mut Declarations) -> bool {
        let (node, path) = self.value(expression, path.clone());
        let Expression::ArrayExpression(list) = node else {
            into.problem = Some(LIST_PROBLEM.into());
            return false;
        };
        self.elements(list, &path, into)
    }

    fn elements(
        &self,
        list: &'a ArrayExpression<'a>,
        path: &Path,
        into: &mut Declarations,
    ) -> bool {
        let mut empty = true;
        for element in &list.elements {
            if let ArrayExpressionElement::SpreadElement(spread) = element {
                empty &= self.list(&spread.argument, path, into);
                continue;
            }
            empty = false;
            let entry = element.as_expression().and_then(|expression| {
                match self.value(expression, path.clone()).0 {
                    Expression::StringLiteral(text) => Some(text.value.display().to_string()),
                    Expression::TemplateLiteral(node) if node.expressions.is_empty() => node.quasis
                        [0]
                    .value
                    .cooked
                    .map(|text| text.display().to_string()),
                    _ => None,
                }
            });
            match entry {
                Some(entry) => into.entries.push(entry),
                None => {
                    let text = match element {
                        ArrayExpressionElement::Elision(_) => "",
                        _ => element.span().source_text(self.source),
                    };
                    into.problem = Some(format!("its owns entry {text} is not a literal string"));
                }
            }
        }
        empty
    }
}

fn read<'a>(program: &'a Program<'a>, source: &'a str) -> Declarations {
    let mut walk = Walk {
        assertions: assertion_names(program),
        scopes: Vec::new(),
        constants: HashMap::new(),
        calls: Vec::new(),
        compared: Vec::new(),
    };
    walk.visit_program(program);
    let reader = Reader {
        source,
        constants: walk.constants,
    };
    let mut result = Declarations::default();
    for site in walk.calls {
        result.oracle_file |= site.property;
        let objects: Vec<Option<Found<'a>>> = site
            .arguments
            .iter()
            .map(|argument| match reader.value((*argument)?, Vec::new()) {
                (Expression::ObjectExpression(object), path) => {
                    let mut found = Found::default();
                    reader.owns(object, &path, &mut found);
                    Some(found)
                }
                _ => None,
            })
            .collect();
        // A list inside an assertion's arguments is data, so it is read aside.
        let mut aside = Declarations::default();
        let into = if site.compared {
            &mut aside
        } else {
            &mut result
        };
        let mut all_empty = true;
        let mut any = false;
        for (index, found) in objects.iter().enumerate() {
            for owned in found.iter().flat_map(|found| &found.owns) {
                any = true;
                let empty = if let Some(value) = owned.value {
                    reader.list(value, &owned.path, into)
                } else {
                    into.problem = Some(LIST_PROBLEM.into());
                    false
                };
                all_empty &= index != 0 || empty;
            }
        }
        result.oracle_file |= !site.compared && any;
        if site.property {
            let options = objects.first().and_then(Option::as_ref);
            let list = match options {
                _ if site.arguments.is_empty() => List::Missing,
                Some(found) if !found.owns.is_empty() => {
                    if all_empty && !found.opaque {
                        List::Empty
                    } else {
                        List::Named
                    }
                }
                Some(found) if !found.opaque => List::Missing,
                _ => List::Unknown,
            };
            result.calls.push(Call {
                start: site.span.start,
                end: site.span.end,
                list,
            });
        }
    }
    result
}

/// JavaScript's `\s`.
fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// The number of the line that `offset` is on, counted as ESLint counts lines.
pub(in crate::wasm) fn line_of(source: &str, offset: u32) -> usize {
    let before = &source[..offset as usize];
    1 + before.matches(['\n', '\r', '\u{2028}', '\u{2029}']).count()
        - before.matches("\r\n").count()
}

/// Whether a `/` after `before` starts a regular expression literal, not a division.
fn starts_regex(before: &str) -> bool {
    let last = before.chars().next_back().unwrap_or('(');
    if last != '+' && last != '-' {
        return "(,=:[!&|?{};+-*%<>~^".contains(last);
    }
    // Pairs of `+` or `-` are postfix operators, which end an operand.
    before.chars().rev().take_while(|c| *c == last).count() % 2 == 1
}

/// A line split at its first `//` outside a string or regular expression literal: the code
/// with each literal's text left out, and the comment.
fn split_line(text: &str) -> (String, Option<&str>) {
    let mut code = String::new();
    let mut quote = None;
    let mut in_class = false;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        if let Some(close) = quote {
            if c == '\\' {
                chars.next();
            } else if close == '/' && (in_class || c == '[') {
                in_class = c != ']';
            } else if c == close {
                quote = None;
                code.push(c);
            }
        } else if c == '/' && text[i + 1..].starts_with('/') {
            return (code, Some(&text[i + 2..]));
        } else {
            if matches!(c, '\'' | '"' | '`')
                || (c == '/' && starts_regex(code.trim_end_matches(js_space)))
            {
                quote = Some(c);
            }
            code.push(c);
        }
    }
    (code, None)
}

/// The test helper or assertion that a contract line's call side uses.
fn helper(code: &str) -> Option<&'static str> {
    let part = |c: char| oxc_syntax::identifier::is_identifier_part(c);
    let first = |name: &str, fits: &dyn Fn(Option<char>, &str) -> bool| {
        code.match_indices(name)
            .find(|(i, _)| fits(code[..*i].chars().next_back(), &code[i + name.len()..]))
            .map(|(i, _)| i)
    };
    let followed = |name: &str, mark: char| {
        first(name, &|before, after| {
            !before.is_some_and(part) && after.trim_start_matches(js_space).starts_with(mark)
        })
    };
    ["expect", "assert", "differs", "observe"]
        .into_iter()
        .filter_map(|name| followed(name, '(').map(|i| (i, name)))
        .min()
        .map(|(_, name)| name)
        .or_else(|| followed("assert", '.').map(|_| "assert"))
        .or_else(|| followed("fc", '.').map(|_| "fc"))
        .or_else(|| {
            first("pass", &|before, after| {
                !before.is_some_and(|c| part(c) || c == '.')
                    && !after.chars().next().is_some_and(part)
                    && !after.trim_start_matches(js_space).starts_with(':')
            })
            .map(|_| "pass")
        })
}

/// An oracle file opens with a block comment whose fenced `call // → result` lines
/// show the public API.
fn law_block(source: &str, comments: &[Comment], first: u32, issues: &mut Vec<String>) {
    let Some(block) = comments
        .iter()
        .find(|comment| comment.is_block() && comment.span.end <= first)
    else {
        issues.push("1: this oracle file has no law block: open it with a block comment that states what it owns, its contract and its laws".into());
        return;
    };
    let start = line_of(source, block.span.start);
    let mut fences: Vec<Vec<(&str, usize)>> = Vec::new();
    let mut open = false;
    for (index, raw) in block
        .content_span()
        .source_text(source)
        .split('\n')
        .enumerate()
    {
        let text = raw
            .trim_start_matches(js_space)
            .strip_prefix('*')
            .map_or(raw, |rest| rest.strip_prefix(js_space).unwrap_or(rest));
        if text.trim_start_matches(js_space).starts_with("```") {
            open = !open;
            if open {
                fences.push(Vec::new());
            }
        } else if open && let Some(fence) = fences.last_mut() {
            fence.push((text, start + index));
        }
    }
    fences.retain(|fence| {
        fence.iter().any(|(text, _)| {
            split_line(text)
                .1
                .is_some_and(|comment| comment.trim_start_matches(js_space).starts_with('→'))
        })
    });
    if fences.is_empty() {
        issues.push(format!(
            "{start}: the law block has no contract: add a fenced code block of `call // → result` lines that call the public API"
        ));
    }
    for &(text, line) in fences.iter().flatten() {
        if let Some(name) = helper(&split_line(text).0) {
            issues.push(format!(
                "{line}: this contract line calls `{name}`, a test helper or assertion, not the public API"
            ));
        }
    }
}

#[wasm_bindgen(js_name = readOracleDeclarations)]
pub fn read_oracle_declarations(file: &str, source: &str) -> Result<String, JsError> {
    let allocator = Allocator::default();
    let parsed = super::parse_source(&allocator, file, source, false)?;
    let mut result = read(&parsed.program, source);
    // JavaScript indexes strings in UTF-16 units.
    let units = |offset: u32| source[..offset as usize].encode_utf16().count() as u32;
    for call in &mut result.calls {
        (call.start, call.end) = (units(call.start), units(call.end));
    }
    Ok(serde_json::to_string(&result)?)
}

/// The `owns` rule, and the law block convention when asked for.
#[wasm_bindgen(js_name = lintOracleDeclarations)]
pub fn lint_oracle_declarations(
    file: &str,
    source: &str,
    require_law_block: bool,
) -> Result<String, JsError> {
    let allocator = Allocator::default();
    let parsed = super::parse_source(&allocator, file, source, false)?;
    let program = &parsed.program;
    let result = read(program, source);
    let mut issues: Vec<String> = result
        .calls
        .iter()
        .filter_map(|call| {
            let problem = match call.list {
                List::Missing => "`oracleProperty` needs an `owns` list",
                List::Empty => "this `owns` list is empty",
                List::Named | List::Unknown => return None,
            };
            Some(format!(
                "{}: {problem}: name the production code whose public guarantees this oracle states, as `owns: ['src/x.ts#fn']`",
                line_of(source, call.start)
            ))
        })
        .collect();
    if require_law_block && result.oracle_file {
        let first = program.directives.first().map(|node| node.span.start);
        let first = first
            .into_iter()
            .chain(program.body.first().map(|node| node.span().start));
        law_block(
            source,
            &program.comments,
            first.min().unwrap_or(u32::MAX),
            &mut issues,
        );
    }
    Ok(serde_json::to_string(&issues)?)
}
