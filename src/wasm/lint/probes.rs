//! `oracle/probe-form`: `__oracleProbe` is called only in the form that a production build
//! removes.

use oxc_ast::{
    AstKind,
    ast::{ChainElement, ClassType, Expression, PropertyKey, TSSignature, TSType},
};
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
    scope::{ScopeFlags, ScopeId},
};

use super::{
    Report,
    syntax::{Definition, Module, Node, identifier, static_text},
};

const PROBE: &str = "__oracleProbe";

pub(super) fn check<'a>(module: &Module<'a>, report: &mut Report<'a>) {
    let owned: Vec<NodeId> = module
        .nodes()
        .filter_map(|node| probe_statement(module, node))
        .flatten()
        .collect();
    for node in module.nodes() {
        let name = match node {
            AstKind::IdentifierName(at) => Some(at.name.as_str()),
            AstKind::IdentifierReference(at) => Some(at.name.as_str()),
            AstKind::BindingIdentifier(at) => Some(at.name.as_str()),
            AstKind::LabelIdentifier(at) => Some(at.name.as_str()),
            _ => static_text(node),
        };
        if name == Some(PROBE) && !owned.contains(&node.node_id()) {
            report.add("probe-form", "probeForm", node, MESSAGE);
        }
    }
}

/// The mentions of the probe that a statement in the required form has.
fn probe_statement<'a>(module: &Module<'a>, node: Node<'a>) -> Option<Vec<NodeId>> {
    let AstKind::ExpressionStatement(statement) = node else {
        return None;
    };
    let Expression::LogicalExpression(probe) = &statement.expression else {
        return None;
    };
    if probe.operator != LogicalOperator::And || !is_guard(module, module.node(&probe.left)) {
        return None;
    }
    let Expression::ChainExpression(chain) = &probe.right else {
        return None;
    };
    let ChainElement::CallExpression(call) = &chain.expression else {
        return None;
    };
    let Expression::StaticMemberExpression(callee) = &call.callee else {
        return None;
    };
    if !call.optional || callee.optional || callee.property.name != PROBE {
        return None;
    }
    let mut mentions = receiver_keys(&callee.object)?;
    let [name, condition] = &call.arguments[..] else {
        return None;
    };
    let (name, condition) = (module.node(name), module.node(condition));
    if matches!(condition, AstKind::SpreadElement(_))
        || !is_probe_name(static_text(name)?)
        || module.descendants(condition).any(is_forbidden)
    {
        return None;
    }
    mentions.push(callee.property.node_id());
    Some(mentions)
}

/// The probe's keys in the cast of `globalThis as { __oracleProbe?: ... }`.
fn receiver_keys(receiver: &Expression<'_>) -> Option<Vec<NodeId>> {
    let is_global = |node: &Expression<'_>| matches!(node, Expression::Identifier(id) if id.name == "globalThis");
    if is_global(receiver) {
        return Some(Vec::new());
    }
    let Expression::TSAsExpression(cast) = receiver else {
        return None;
    };
    if !is_global(&cast.expression) {
        return None;
    }
    let TSType::TSTypeLiteral(literal) = &cast.type_annotation else {
        return Some(Vec::new());
    };
    let keys = literal.members.iter().filter_map(|member| match member {
        TSSignature::TSPropertySignature(at) => match &at.key {
            PropertyKey::StaticIdentifier(key) if key.name == PROBE => Some(key.node_id()),
            _ => None,
        },
        _ => None,
    });
    Some(keys.collect())
}

/// Whether a name has the form `package#name`.
fn is_probe_name(name: &str) -> bool {
    let Some((package, name)) = name.split_once('#') else {
        return false;
    };
    let part = |text: &str, first: fn(&char) -> bool, rest: fn(char) -> bool| {
        text.chars().next().is_some_and(|c| first(&c)) && text.chars().all(rest)
    };
    part(
        package,
        char::is_ascii_lowercase,
        |c| matches!(c, 'a'..='z' | '0'..='9' | '-'),
    ) && part(
        name,
        char::is_ascii_alphabetic,
        |c| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-'),
    )
}

/// Whether a condition with this node may change or wait for something.
fn is_forbidden(node: Node<'_>) -> bool {
    match node {
        AstKind::AssignmentExpression(_)
        | AstKind::UpdateExpression(_)
        | AstKind::NewExpression(_)
        | AstKind::AwaitExpression(_)
        | AstKind::YieldExpression(_)
        | AstKind::Function(_) => true,
        AstKind::Class(at) => at.r#type == ClassType::ClassExpression,
        AstKind::UnaryExpression(at) => at.operator == UnaryOperator::Delete,
        AstKind::ArrowFunctionExpression(at) => !at.is_expression(),
        _ => false,
    }
}

/// Whether `node` is `probing`, and names the guard's `const` in the nearest function.
fn is_guard<'a>(module: &Module<'a>, node: Node<'a>) -> bool {
    if identifier(node) != Some("probing") {
        return false;
    }
    let Some(symbol) = module.find(node, "probing") else {
        return false;
    };
    let scoping = module.scoping();
    let function = variable_scope(module, module.scope(node));
    scoping.scope_flags(function).is_function()
        && variable_scope(module, scoping.symbol_scope_id(symbol)) == function
        && scoping.symbol_redeclarations(symbol).is_empty()
        && matches!(module.defined(symbol), Definition::Variable(_))
        && module
            .constant(node)
            .is_some_and(|init| is_guard_value(module, init))
}

/// The scope that a `var` in `scope` would belong to.
fn variable_scope(module: &Module<'_>, scope: ScopeId) -> ScopeId {
    let scoping = module.scoping();
    scoping
        .scope_ancestors(scope)
        .find(|scope| scoping.scope_flags(*scope).intersects(ScopeFlags::Var))
        .unwrap_or(scope)
}

/// Whether `node` is
/// `typeof process === 'undefined' ? false : process.env.NODE_ENV !== 'production'`.
fn is_guard_value<'a>(module: &Module<'a>, node: Node<'a>) -> bool {
    let AstKind::ConditionalExpression(at) = node else {
        return false;
    };
    let Some((kind, "undefined")) = comparison(module, &at.test, BinaryOperator::StrictEquality)
    else {
        return false;
    };
    let Some((environment, "production")) =
        comparison(module, &at.alternate, BinaryOperator::StrictInequality)
    else {
        return false;
    };
    matches!(kind, AstKind::UnaryExpression(at) if at.operator == UnaryOperator::Typeof
        && identifier(module.node(&at.argument)) == Some("process"))
        && matches!(&at.consequent, Expression::BooleanLiteral(value) if !value.value)
        && module.member(environment).is_some_and(|member| {
            member.dot() == Some("NODE_ENV") && module.is_process_env(member.object)
        })
}

/// The left side and the right side's text of a comparison with `operator`.
fn comparison<'a>(
    module: &Module<'a>,
    node: &'a Expression<'a>,
    operator: BinaryOperator,
) -> Option<(Node<'a>, &'a str)> {
    match node {
        Expression::BinaryExpression(at) if at.operator == operator => {
            Some((module.node(&at.left), static_text(module.node(&at.right))?))
        }
        _ => None,
    }
}

const MESSAGE: &str = "`__oracleProbe` is called only as the statement `probing && globalThis.__oracleProbe?.('package#name', condition)`, where the nearest function declares `const probing = typeof process === 'undefined' ? false : process.env.NODE_ENV !== 'production'` and the condition changes nothing";
