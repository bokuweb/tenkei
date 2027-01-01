//! Edits that no input can show, or that only unusual inputs show. The report
//! explains a survivor with them. They never skip a mutant.

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, Statement, TSType},
};
use oxc_span::{GetSpan, Span};

/// Names that a function binds. A read of one calls no code.
#[derive(Default)]
pub struct Locals<'s>(Vec<Vec<Local<'s>>>);

struct Local<'s> {
    name: &'s str,
    number: bool,
}

impl<'s> Locals<'s> {
    pub fn enter(&mut self, kind: AstKind<'_>, source: &'s str) {
        match kind {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => self.0.push(Vec::new()),
            AstKind::FormalParameter(node) => {
                let number = node
                    .type_annotation
                    .as_ref()
                    .is_some_and(|t| matches!(t.type_annotation, TSType::TSNumberKeyword(_)));
                if let BindingPattern::BindingIdentifier(name) = &node.pattern
                    && number
                {
                    self.add(name.span, true, source);
                }
            }
            AstKind::BindingIdentifier(node) => self.add(node.span, false, source),
            _ => {}
        }
    }

    pub fn leave(&mut self, kind: AstKind<'_>) {
        if matches!(
            kind,
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        ) {
            self.0.pop();
        }
    }

    fn add(&mut self, span: Span, number: bool, source: &'s str) {
        if let Some(scope) = self.0.last_mut() {
            let name = span.source_text(source);
            if !scope.iter().any(|local| local.name == name) {
                scope.push(Local { name, number });
            }
        }
    }

    fn find(&self, name: &str) -> Option<&Local<'s>> {
        self.0
            .iter()
            .rev()
            .flatten()
            .find(|local| local.name == name)
    }
}

/// A name or a number has the same value wherever it appears.
fn operand<'s>(expr: &Expression<'_>, source: &'s str) -> Option<&'s str> {
    let inner = expr.get_inner_expression();
    matches!(
        inner,
        Expression::Identifier(_) | Expression::NumericLiteral(_) | Expression::BigIntLiteral(_)
    )
    .then(|| inner.span().source_text(source))
}

fn returned<'s>(statement: &Statement<'_>, source: &'s str) -> Option<&'s str> {
    match statement {
        Statement::ReturnStatement(node) => operand(node.argument.as_ref()?, source),
        Statement::BlockStatement(node) if node.body.len() == 1 => returned(&node.body[0], source),
        _ => None,
    }
}

/// The values of both branches, if each one is only an operand. Without an
/// else, the next statement is the other branch.
fn branches<'s>(path: &[AstKind<'_>], at: usize, source: &'s str) -> Option<[&'s str; 2]> {
    match path[at] {
        AstKind::ConditionalExpression(node) => Some([
            operand(&node.consequent, source)?,
            operand(&node.alternate, source)?,
        ]),
        AstKind::IfStatement(node) => {
            let yes = returned(&node.consequent, source)?;
            let no = match &node.alternate {
                Some(other) => returned(other, source)?,
                None => {
                    let list = match path.get(at.checked_sub(1)?)? {
                        AstKind::FunctionBody(body) => &body.statements,
                        AstKind::BlockStatement(block) => &block.body,
                        _ => return None,
                    };
                    let next = list.iter().position(|item| item.span() == node.span)? + 1;
                    returned(list.get(next)?, source)?
                }
            };
            Some([yes, no])
        }
        _ => None,
    }
}

#[derive(Default)]
struct Parts {
    logical: bool,
    ordering: bool,
}

/// Whether a condition only compares names and numbers.
fn pure(expr: &Expression<'_>, locals: &Locals<'_>, source: &str, parts: &mut Parts) -> bool {
    match expr.get_inner_expression() {
        Expression::Identifier(name) => locals.find(name.span.source_text(source)).is_some(),
        Expression::NumericLiteral(_) | Expression::BigIntLiteral(_) => true,
        Expression::UnaryExpression(node) => {
            node.operator.as_str() == "!" && pure(&node.argument, locals, source, parts)
        }
        Expression::LogicalExpression(node) => {
            parts.logical = true;
            pure(&node.left, locals, source, parts) && pure(&node.right, locals, source, parts)
        }
        Expression::BinaryExpression(node) => {
            let op = node.operator.as_str();
            parts.ordering |= ["<", "<=", ">", ">="].contains(&op);
            (parts.ordering || ["===", "!=="].contains(&op))
                && pure(&node.left, locals, source, parts)
                && pure(&node.right, locals, source, parts)
        }
        _ => false,
    }
}

fn test_of<'a, 'b>(kind: &'b AstKind<'a>) -> Option<&'b Expression<'a>> {
    match kind {
        AstKind::IfStatement(node) => Some(&node.test),
        AstKind::ConditionalExpression(node) => Some(&node.test),
        _ => None,
    }
}

/// Both branches give the same value, so the condition decides nothing.
fn undecided(path: &[AstKind<'_>], at: usize, locals: &Locals<'_>, source: &str) -> bool {
    let Some(test) = test_of(&path[at]) else {
        return false;
    };
    let mut parts = Parts::default();
    // A comparison can call the valueOf of an object, and a logical operator
    // decides whether it does.
    pure(test, locals, source, &mut parts)
        && !(parts.logical && parts.ordering)
        && branches(path, at, source).is_some_and(|[yes, no]| yes == no)
}

pub fn binary(
    path: &[AstKind<'_>],
    locals: &Locals<'_>,
    source: &str,
    nearest: bool,
) -> Option<&'static str> {
    let site = path.last()?;
    if let AstKind::LogicalExpression(node) = site
        && node.operator.as_str() != "??"
        && let (Expression::Identifier(a), Expression::Identifier(b)) = (
            node.left.get_inner_expression(),
            node.right.get_inner_expression(),
        )
        && a.name == b.name
        && locals.find(a.name.as_str()).is_some()
    {
        return Some("dead code");
    }
    let holder = path.iter().rposition(|kind| {
        test_of(kind).is_some_and(|t| t.span().contains_inclusive(site.span()))
    })?;
    if undecided(path, holder, locals, source) {
        return Some("dead code");
    }
    // An ordering and its nearest neighbor disagree only about equal operands,
    // and then both branches give one of the two.
    if let AstKind::BinaryExpression(node) = site
        && nearest
        && ["<", "<=", ">", ">="].contains(&node.operator.as_str())
        && test_of(&path[holder])?.get_inner_expression().span() == node.span
    {
        let [a, b] = [operand(&node.left, source)?, operand(&node.right, source)?];
        let [yes, no] = branches(path, holder, source)?;
        if (yes, no) != (a, b) && (yes, no) != (b, a) {
            return None;
        }
        // Whether a number can be a zero. Nothing else has two equal values that differ.
        let zero = |expr: &Expression<'_>| match expr.get_inner_expression() {
            Expression::NumericLiteral(node) => Some(node.value == 0.0),
            Expression::Identifier(name) => locals.find(name.name.as_str())?.number.then_some(true),
            _ => None,
        };
        return Some(if zero(&node.left)? && zero(&node.right)? {
            "signed zero"
        } else {
            "outside annotation"
        });
    }
    None
}

pub fn condition(
    path: &[AstKind<'_>],
    locals: &Locals<'_>,
    source: &str,
    test: &Expression<'_>,
    forced: bool,
) -> Option<&'static str> {
    let at = path.len() - 1;
    if undecided(path, at, locals, source) {
        return Some("dead code");
    }
    // `x === 5 ? 5 : x` is `x`.
    let Expression::BinaryExpression(node) = test.get_inner_expression() else {
        return None;
    };
    let equal = match node.operator.as_str() {
        "===" => true,
        "!==" => false,
        _ => return None,
    };
    let exact = |expr: &Expression<'_>| matches!(expr.get_inner_expression(), Expression::NumericLiteral(n) if n.value != 0.0);
    let local = |expr: &Expression<'_>| matches!(expr.get_inner_expression(), Expression::Identifier(n) if locals.find(n.name.as_str()).is_some());
    let [a, b] = [operand(&node.left, source)?, operand(&node.right, source)?];
    let [yes, no] = branches(path, at, source)?;
    let operands = (yes, no) == (a, b) || (yes, no) == (b, a);
    let tied = exact(&node.left) && local(&node.right) || local(&node.left) && exact(&node.right);
    (operands && tied && forced != equal).then_some("dead code")
}
