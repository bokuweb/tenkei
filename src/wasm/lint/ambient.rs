//! Reads of a clock, of randomness or of a timer, which a replay cannot repeat:
//! `oracle/pure-model` and `oracle/replayable-seed`.

use oxc_ast::{
    AstKind,
    ast::{ArrayExpression, AssignmentTargetProperty, CallExpression},
};
use oxc_span::GetSpan;
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator},
};

use super::{
    Report, Settings,
    frameworks::{fixed_seed_call, is_property_source},
    syntax::{Definition, Module, Node, identifier, is_undefined, key_name},
};

const PURE: &str = "pure-model";
const SEED: &str = "replayable-seed";
const MEMBERS: &[(&str, &str)] = &[
    ("Date", "now"),
    ("Math", "random"),
    ("performance", "now"),
    ("crypto", "getRandomValues"),
    ("crypto", "randomUUID"),
];
const TIMERS: &[&str] = &[
    "setTimeout",
    "setInterval",
    "setImmediate",
    "queueMicrotask",
];

fn is_date(node: Node<'_>) -> bool {
    identifier(node) == Some("Date")
}

/// The `a.b` of a call, when it reads the clock or randomness.
fn ambient_member<'a>(module: &Module<'a>, call: &'a CallExpression<'a>) -> Option<String> {
    let (object, name) = module.dotted(module.node(&call.callee))?;
    MEMBERS
        .contains(&(object, name))
        .then(|| format!("{object}.{name}()"))
}

struct Read<'a> {
    call: String,
    through: Option<&'a str>,
}

/// The first ambient read in a function's body, or in a function of this file that it calls.
fn ambient_read<'a>(
    module: &Module<'a>,
    function: Node<'a>,
    seen: &mut Vec<NodeId>,
) -> Option<Read<'a>> {
    if seen.contains(&function.node_id()) {
        return None;
    }
    seen.push(function.node_id());
    let read = |call: String| {
        Some(Read {
            call,
            through: None,
        })
    };
    module
        .descendants(module.body(function)?)
        .find_map(|node| match node {
            AstKind::NewExpression(at)
                if at.arguments.is_empty() && is_date(module.node(&at.callee)) =>
            {
                read("new Date()".into())
            }
            AstKind::CallExpression(call) => {
                if let Some(member) = ambient_member(module, call) {
                    return read(member);
                }
                let callee = module.node(&call.callee);
                let name = identifier(callee)?;
                if TIMERS.contains(&name) {
                    return read(format!("{name}()"));
                }
                let inner = ambient_read(module, module.function(callee)?, seen)?;
                Some(Read {
                    through: inner.through.or(Some(name)),
                    ..inner
                })
            }
            _ => None,
        })
}

pub(super) fn check_parts<'a>(module: &Module<'a>, report: &mut Report<'a>) {
    for node in module.nodes() {
        let AstKind::CallExpression(call) = node else {
            continue;
        };
        let callee = module.node(&call.callee);
        let is_property = identifier(callee) == Some("oracleProperty")
            && matches!(module.definition_of(callee),
                Some(Definition::Import(import)) if is_property_source(import.source));
        let options = call.arguments.first().map(|options| module.node(options));
        let (true, Some(AstKind::ObjectExpression(options))) = (is_property, options) else {
            continue;
        };
        for property in &options.properties {
            let property = module.node(property);
            let Some((Some(part), value)) = module.property(property) else {
                continue;
            };
            let result = match part {
                "model" => "expectation",
                "check" => "verdict",
                "reached" => "set of reached states",
                "predict" => "state prediction",
                _ => continue,
            };
            let read = module
                .function(value)
                .and_then(|function| ambient_read(module, function, &mut Vec::new()));
            let Some(read) = read else { continue };
            let through = read
                .through
                .map_or(String::new(), |name| format!(" through `{name}`"));
            report.add(
                PURE,
                "impure",
                property,
                format!("`{part}` calls `{}`{through}, so the same history can get a different {result}: let the driver record anything that comes from the clock or the environment", read.call),
            );
        }
    }
}

/// The first ambient call in an expression. `new Date(value)` repeats, whatever its value.
fn ambient_call<'a>(module: &Module<'a>, node: Node<'a>) -> Option<String> {
    let mut skipped = 0;
    for node in module.descendants(node) {
        if node.span().start < skipped {
            continue;
        }
        match node {
            AstKind::NewExpression(at) if is_date(module.node(&at.callee)) => {
                if at.arguments.is_empty() {
                    return Some("new Date()".into());
                }
                skipped = at.span.end;
            }
            AstKind::CallExpression(at) => {
                if let Some(call) = ambient_member(module, at) {
                    return Some(call);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `node` is `oraclePropertyOptions(...).seed ?? fallback`, whose fallback is the
/// random campaign of a run that replays nothing.
fn is_shared_fallback<'a>(module: &Module<'a>, node: Node<'a>) -> bool {
    let AstKind::LogicalExpression(at) = node else {
        return false;
    };
    at.operator == LogicalOperator::Coalesce
        && module.member(module.node(&at.left)).is_some_and(|left| {
            left.word() == Some("seed")
                && matches!(left.object, AstKind::CallExpression(call)
                        if identifier(module.node(&call.callee)) == Some("oraclePropertyOptions"))
        })
}

/// Where a `seed` property takes its value from, in an object or in a pattern with a default.
fn seed_value<'a>(module: &Module<'a>, node: Node<'a>) -> Option<Node<'a>> {
    let (key, value) = match node {
        AstKind::BindingProperty(at) => (key_name(&at.key), module.node(&at.value)),
        AstKind::ObjectAssignmentTarget(_) => return None,
        _ => module.property(node)?,
    };
    (key == Some("seed")).then_some(value)
}

pub(super) fn check_seeds<'a>(module: &Module<'a>, settings: &Settings, report: &mut Report<'a>) {
    if settings.implements(module.file) {
        return;
    }
    let ambient = |call: String| {
        format!(
            "this seed comes from `{call}`, so a replay cannot select it and two runs draw different histories: use a constant, a recorded seed or `oraclePropertyOptions(runs, id)`"
        )
    };
    for node in module.nodes() {
        if let Some(seed) = fixed_seed_call(module, node).and_then(|call| call.arguments.first()) {
            let seed = module.node(seed);
            if let Some(call) = ambient_call(module, seed) {
                report.add(SEED, "ambientSeed", seed, ambient(call));
            }
        }
        if let AstKind::ObjectAssignmentTarget(target) = node {
            for property in &target.properties {
                if let Some(call) = assigned_default(module, property) {
                    report.add(SEED, "ambientSeed", property.span(), ambient(call));
                }
            }
        }
        let Some(value) = seed_value(module, node) else {
            continue;
        };
        if !is_shared_fallback(module, value)
            && let Some(call) = ambient_call(module, value)
        {
            report.add(SEED, "ambientSeed", node, ambient(call));
        } else if is_undefined(value) || is_undefined_row(module, node, value) {
            let prefix = &settings.env_prefix;
            report.add(
                SEED,
                "undefinedSeed",
                node,
                format!("this seed can be `undefined`, so fast-check draws one that {prefix}_SEED and {prefix}_PATH cannot replay: use `seed === undefined ? oraclePropertyOptions(runs, id) : {{ seed, ... }}`"),
            );
        }
    }
}

/// The ambient call in the default of `({ seed = ... } = value)`.
fn assigned_default<'a>(
    module: &Module<'a>,
    property: &'a AssignmentTargetProperty<'a>,
) -> Option<String> {
    match property {
        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(at)
            if at.binding.name == "seed" =>
        {
            ambient_call(module, module.node(at.init.as_ref()?))
        }
        AssignmentTargetProperty::AssignmentTargetPropertyProperty(at)
            if key_name(&at.name) == Some("seed") =>
        {
            ambient_call(module, module.node(&at.binding))
        }
        _ => None,
    }
}

/// Whether `value` is the first parameter of an `.each(table)` body whose table has
/// `undefined`, used where nothing excludes it.
fn is_undefined_row<'a>(module: &Module<'a>, property: Node<'a>, value: Node<'a>) -> bool {
    let Some(Definition::Parameter {
        function,
        index: Some(0),
    }) = module.definition_of(value)
    else {
        return false;
    };
    let Some(name) = identifier(value) else {
        return false;
    };
    each_table(module, function)
        .and_then(|table| array(module, table))
        .is_some_and(|table| {
            table
                .elements
                .iter()
                .any(|row| is_undefined(module.node(row)))
        })
        && !is_known_defined(module, property, name)
}

/// The table of `test.each(table)(name, body)`, for a body passed inline or by name.
fn each_table<'a>(module: &Module<'a>, function: Node<'a>) -> Option<Node<'a>> {
    let table_of = |body: Node<'a>| {
        let AstKind::CallExpression(call) = module.parent(body) else {
            return None;
        };
        if call.arguments.get(1)?.node_id() != body.node_id() {
            return None;
        }
        let AstKind::CallExpression(each) = module.node(&call.callee) else {
            return None;
        };
        let member = module.member(module.node(&each.callee))?;
        (member.word() == Some("each"))
            .then(|| each.arguments.first())?
            .map(|table| module.node(table))
    };
    if let Some(table) = table_of(function) {
        return Some(table);
    }
    let declared = match (function, module.parent(function)) {
        (AstKind::Function(at), _) if at.is_declaration() => at.id.as_ref()?.symbol_id.get(),
        (_, AstKind::VariableDeclarator(at)) => at.id.get_binding_identifier()?.symbol_id.get(),
        _ => None,
    }?;
    module
        .scoping()
        .get_resolved_references(declared)
        .find_map(|reference| table_of(module.at(reference.node_id())))
}

fn array<'a>(module: &Module<'a>, node: Node<'a>) -> Option<&'a ArrayExpression<'a>> {
    if let AstKind::ArrayExpression(array) = node {
        return Some(array);
    }
    let Definition::Variable(at) = module.definition_of(node)? else {
        return None;
    };
    match module.node(at.init.as_ref()?) {
        AstKind::ArrayExpression(array) => Some(array),
        _ => None,
    }
}

/// Whether `node` is on a branch where a comparison shows that `name` is not `undefined`.
fn is_known_defined<'a>(module: &Module<'a>, node: Node<'a>, name: &str) -> bool {
    let defined_when = |test: Node<'a>| {
        let AstKind::BinaryExpression(at) = test else {
            return None;
        };
        let sides = [module.node(&at.left), module.node(&at.right)];
        if !sides.iter().any(|side| identifier(*side) == Some(name))
            || !sides.iter().any(|side| is_undefined(*side))
        {
            return None;
        }
        match at.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => Some(false),
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => Some(true),
            _ => None,
        }
    };
    let mut child = node;
    while !matches!(child, AstKind::Program(_)) {
        let parent = module.parent(child);
        let id = child.node_id();
        let (test, consequent) = match parent {
            AstKind::ConditionalExpression(at) => (&at.test, at.consequent.node_id()),
            AstKind::IfStatement(at) => (&at.test, at.consequent.node_id()),
            _ => {
                child = parent;
                continue;
            }
        };
        if test.node_id() != id && defined_when(module.node(test)) == Some(consequent == id) {
            return true;
        }
        child = parent;
    }
    false
}
