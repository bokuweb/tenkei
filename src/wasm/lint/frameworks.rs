//! Imports of the oracle framework: `tenkei/oracles` or `@tanstack/oracles`.

use oxc_ast::{AstKind, ast::CallExpression};

use super::syntax::{Definition, Import, ImportName, Module, Node, identifier};

const ENTRIES: &[&str] = &[
    "@tanstack/oracles",
    "tenkei/oracles",
    "tenkei/oracles/core",
    "tenkei/oracles/vitest",
    "tenkei/oracles/compat",
];
const ROUTE_ENTRIES: &[&str] = &["@tanstack/oracles/route", "tenkei/oracles/route"];
/// The shared conditions that only a replay makes true.
pub(super) const REPLAY_CONDITIONS: &[&str] = &["oracleReplayRequested", "oracleReplaySkips"];

pub(super) fn is_tenkei_entry(source: &str) -> bool {
    source.starts_with("tenkei/") && is_entry(source)
}

pub(super) fn is_entry(source: &str) -> bool {
    ENTRIES.contains(&source)
}

/// Whether `source` ends in the framework module `name`, as a project's shim does.
fn is_shim(source: &str, name: &str) -> bool {
    let path = source.strip_suffix(".js").unwrap_or(source);
    path.strip_suffix(name)
        .is_some_and(|directory| directory.is_empty() || directory.ends_with('/'))
}

/// Whether `source` exports `oracleProperty`.
pub(super) fn is_property_source(source: &str) -> bool {
    is_entry(source) || is_shim(source, "oracle-property")
}

/// Whether `source` exports the replay and seed helpers.
fn is_helper_source(source: &str) -> bool {
    is_entry(source)
        || ROUTE_ENTRIES.contains(&source)
        || is_shim(source, "oracle-config")
        || is_shim(source, "oracle-route")
}

fn imported_callee<'a>(module: &Module<'a>, node: Node<'a>) -> Option<(&'a str, Import<'a>)> {
    let AstKind::CallExpression(call) = node else {
        return None;
    };
    let callee = module.node(&call.callee);
    match module.definition_of(callee)? {
        Definition::Import(import) => Some((identifier(callee)?, import)),
        _ => None,
    }
}

/// Whether `node` calls one of the replay helpers, which are false in an ordinary run.
pub(super) fn is_replay_condition<'a>(module: &Module<'a>, node: Node<'a>) -> bool {
    imported_callee(module, node).is_some_and(|(name, import)| {
        REPLAY_CONDITIONS.contains(&name) && is_helper_source(import.source)
    })
}

/// The seed argument of a call of `oracleFixedSeed`, under any local name.
pub(super) fn fixed_seed_call<'a>(
    module: &Module<'a>,
    node: Node<'a>,
) -> Option<&'a CallExpression<'a>> {
    let (_, import) = imported_callee(module, node)?;
    let AstKind::CallExpression(call) = node else {
        return None;
    };
    (import.name == ImportName::Named("oracleFixedSeed") && is_helper_source(import.source))
        .then_some(call)
}

/// Whether `node` calls Tenkei's `setOracleTest`, whose argument is how every property of
/// the file registers.
pub(super) fn is_runner_call<'a>(module: &Module<'a>, node: Node<'a>) -> bool {
    imported_callee(module, node).is_some_and(|(_, import)| {
        import.name == ImportName::Named("setOracleTest") && is_entry(import.source)
    })
}
