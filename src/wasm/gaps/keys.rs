use oxc_ast::{
    AstKind,
    ast::{CallExpression, Class, Expression, MethodDefinition, MethodDefinitionKind, PropertyKey},
};
use oxc_ast_visit::{VisitJs, walk_js};
use oxc_span::{GetSpan, Span};
use wasm_bindgen::JsValue;

use crate::mutation::OracleKeyIndex;

pub(super) struct Keys<'a> {
    pub tokens: &'a [oxc_parser::Token],
    pub path: Vec<AstKind<'a>>,
    pub file: &'a str,
    pub normalize: Option<js_sys::Function>,
    pub anchors: std::collections::BTreeMap<(u32, u32), String>,
    pub index: OracleKeyIndex,
    pub super_until: u32,
}

#[derive(serde::Serialize)]
pub(super) struct Unit {
    name: String,
    start: u32,
    end: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    data: bool,
}

/// Looks through parentheses and chains such as `module.exports = exports = fn`.
fn assigns_function(value: &Expression<'_>) -> bool {
    match value.without_parentheses() {
        Expression::AssignmentExpression(a) => assigns_function(&a.right),
        value => value.is_function(),
    }
}

struct SuperCall(bool);

impl<'a> VisitJs<'a> for SuperCall {
    fn visit_class(&mut self, _: &Class<'a>) {}

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if matches!(call.callee, Expression::Super(_)) {
            self.0 = true;
        } else {
            walk_js::walk_call_expression(self, call);
        }
    }
}

impl Keys<'_> {
    // A mutant in a parameter or early statement can prevent super() from running.
    pub fn guard_constructor(&mut self, method: &MethodDefinition<'_>) {
        if self.normalize.is_none() || method.kind != MethodDefinitionKind::Constructor {
            return;
        }
        if let Some(body) = &method.value.body {
            let mut found = SuperCall(false);
            for statement in &body.statements {
                found.visit_statement(statement);
                if found.0 {
                    self.super_until = self.super_until.max(statement.span().end);
                    break;
                }
            }
        }
    }

    // OXC spans only the expression inside a computed name. TypeScript
    // includes both brackets, even with comments around the expression.
    fn name_span(&self, key: &PropertyKey<'_>) -> Span {
        let inner = key.span();
        if !key.is_computed() {
            return inner;
        }
        let first = self.tokens.partition_point(|t| t.start() < inner.start);
        let after = self.tokens.partition_point(|t| t.start() < inner.end);
        match (self.tokens[..first].last(), self.tokens.get(after)) {
            (Some(open), Some(close)) => Span::new(open.start(), close.end()),
            _ => inner,
        }
    }

    fn owner(&self, text: &str) -> Option<String> {
        (0..self.path.len())
            .rev()
            .find_map(|i| self.name_at(i, text))
    }

    /// The node just entered, if it is a function or module data that an
    /// `owns` entry can name. Data does not cover the functions it holds.
    pub fn unit(&self, text: &str) -> Option<Unit> {
        let last = self.path.len() - 1;
        let node = self.path[last];
        // Overloads, abstract methods and bare declarations hold no code.
        if match node {
            AstKind::Function(f) => f.body.is_none(),
            AstKind::MethodDefinition(m) => m.value.body.is_none(),
            AstKind::VariableDeclarator(v) => v.init.is_none(),
            _ => false,
        } {
            return None;
        }
        let name = self.name_at(last, text).or_else(|| {
            let exported = self.path[..last]
                .iter()
                .rposition(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)))?;
            (node.is_function_like()
                && matches!(self.path[exported], AstKind::ExportDefaultDeclaration(_)))
            .then(|| "default".into())
        })?;
        let data = matches!(node, AstKind::VariableDeclarator(v)
            if !v.init.as_ref().is_some_and(Expression::is_function));
        let Span { start, end, .. } = node.span();
        Some(Unit {
            name,
            start,
            end,
            data,
        })
    }

    fn name_at(&self, i: usize, text: &str) -> Option<String> {
        let member = |span: Span| {
            let class = self.path.iter().rev().find_map(|kind| match kind {
                AstKind::Class(c) => Some(c.id.as_ref().map_or("<class>", |id| id.name.as_str())),
                _ => None,
            });
            format!("{}.{}", class.unwrap_or("<class>"), span.source_text(text))
        };
        match &self.path[i] {
            AstKind::Function(f) if f.is_declaration() => {
                return Some(
                    f.id.as_ref()
                        .map_or("default", |id| id.name.as_str())
                        .into(),
                );
            }
            AstKind::MethodDefinition(m) => return Some(member(self.name_span(&m.key))),
            AstKind::PropertyDefinition(p)
                if p.key.is_identifier()
                    && p.value.as_ref().is_some_and(Expression::is_function) =>
            {
                return Some(member(p.key.span()));
            }
            AstKind::AccessorProperty(p)
                if p.key.is_identifier()
                    && p.value.as_ref().is_some_and(Expression::is_function) =>
            {
                return Some(member(p.key.span()));
            }
            AstKind::ObjectMethodProperty(p) => {
                return Some(self.name_span(&p.key).source_text(text).into());
            }
            AstKind::ObjectProperty(p) if p.key.is_identifier() && p.value.is_function() => {
                return Some(p.key.span().source_text(text).into());
            }
            AstKind::VariableDeclarator(v)
                if v.init.as_ref().is_some_and(Expression::is_function)
                    || self.path[..i].iter().all(|k| {
                        matches!(
                            k,
                            AstKind::Program(_)
                                | AstKind::VariableDeclaration(_)
                                | AstKind::ExportDeclaration(_)
                        )
                    }) =>
            {
                if let Some(id) = v.id.get_binding_identifier() {
                    return Some(id.name.to_string());
                }
            }
            AstKind::AssignmentExpression(a) if assigns_function(&a.right) => {
                let target = a.left.span().source_text(text);
                if target == "module.exports" {
                    return Some("default".into());
                }
                if let Some(name) = target
                    .strip_prefix("module.exports.")
                    .or_else(|| target.strip_prefix("exports."))
                    && !name.contains('.')
                {
                    return Some(name.into());
                }
            }
            AstKind::ExportDefaultDeclaration(_)
                if self.path[i + 1..].iter().any(|k| k.is_function_like()) =>
            {
                return Some("default".into());
            }
            _ => {}
        }
        None
    }

    fn anchor(&self) -> Option<Span> {
        let site = self.path.last()?.span();
        for (i, node) in self.path.iter().enumerate().rev() {
            let name = match node {
                AstKind::MethodDefinition(m) => Some(&m.key),
                AstKind::ObjectMethodProperty(m) => Some(&m.key),
                AstKind::PropertyDefinition(p) => Some(&p.key),
                AstKind::AccessorProperty(p) => Some(&p.key),
                _ => None,
            };
            if let Some(key) = name
                && key.is_computed()
                && key.span().contains_inclusive(site)
            {
                return Some(self.name_span(key));
            }
            if matches!(node, AstKind::VariableDeclaration(_))
                && matches!(
                    self.path[..i].last(),
                    Some(
                        AstKind::ExportDeclaration(_)
                            | AstKind::ForStatement(_)
                            | AstKind::ForInStatement(_)
                            | AstKind::ForOfStatement(_)
                    )
                )
            {
                continue;
            }
            if node.is_statement()
                || node.is_declaration()
                || matches!(
                    node,
                    AstKind::PropertyDefinition(_)
                        | AstKind::AccessorProperty(_)
                        | AstKind::FormalParameter(_)
                        | AstKind::TSEnumMember(_)
                        | AstKind::Decorator(_)
                )
            {
                return Some(node.span());
            }
        }
        None
    }

    pub fn key(&mut self, text: &str, op: &str) -> Option<String> {
        let normalize = self.normalize.as_ref()?;
        if self.path.last()?.span().start < self.super_until {
            return None;
        }
        let span = self.anchor()?;
        let owner = self.owner(text);
        let anchor = self
            .anchors
            .entry((span.start, span.end))
            .or_insert_with(|| {
                normalize
                    .call1(
                        &JsValue::UNDEFINED,
                        &JsValue::from_str(span.source_text(text)),
                    )
                    .unwrap_or_else(|error| wasm_bindgen::throw_val(error))
                    .as_string()
                    .unwrap_or_else(|| wasm_bindgen::throw_str("Invalid token anchor"))
            });
        Some(self.index.next(self.file, owner.as_deref(), op, anchor))
    }
}
