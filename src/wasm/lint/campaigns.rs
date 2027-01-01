//! `oracle/oracle-property-only`: generated histories run through `oracleProperty` alone.

use oxc_ast::AstKind;
use oxc_span::GetSpan;

use super::{
    Report, Settings,
    syntax::{Definition, ImportName, Module, Node},
    values::Values,
};

const RULE: &str = "oracle-property-only";
const FAST_CHECK: &[&str] = &["fast-check", "@fast-check/vitest"];
const CAMPAIGNS: &[&str] = &["assert", "check"];
const LEGACY: &[&str] = &["createOracleReach", "runOracleCampaign"];

pub(super) fn check<'a>(values: &Values<'_, 'a>, settings: &Settings, report: &mut Report<'a>) {
    let module = &*values.module;
    if settings.implements(module.file) {
        return;
    }
    for node in module.nodes() {
        match node {
            AstKind::CallExpression(call) => {
                let callee = module.node(&call.callee);
                let text = module.text(callee.span());
                if registers_property(values, callee) {
                    report.add(
                        RULE,
                        "rawProperty",
                        node,
                        format!("`{text}` registers a raw fast-check property, {HINT}"),
                    );
                } else if runs_campaign(module, callee) {
                    report.add(
                        RULE,
                        "rawCampaign",
                        node,
                        format!("`{text}` runs a raw property campaign, {HINT}"),
                    );
                }
            }
            AstKind::ImportSpecifier(at) => {
                let name = at.imported.name().as_str();
                if LEGACY.contains(&name) {
                    report.add(
                        RULE,
                        "legacyImport",
                        node,
                        format!("`{name}` is a legacy campaign API whose reach depends on the seed: use `oracleProperty` with constructed histories"),
                    );
                }
            }
            _ => {}
        }
    }
}

/// Whether a callee is the `.prop` of a test function.
fn registers_property<'a>(values: &Values<'_, 'a>, callee: Node<'a>) -> bool {
    values.module.member(callee).is_some()
        && values
            .test(callee)
            .is_some_and(|test| test.own().last() == Some(&"prop") && test.registers())
}

/// Whether a callee is fast-check's `assert` or `check`.
fn runs_campaign<'a>(module: &Module<'a>, callee: Node<'a>) -> bool {
    let import = |node| match module.definition_of(node) {
        Some(Definition::Import(import)) if FAST_CHECK.contains(&import.source) => Some(import),
        _ => None,
    };
    match module.member(callee) {
        Some(member) => {
            member.dot().is_some_and(|name| CAMPAIGNS.contains(&name))
                && import(member.object).is_some()
        }
        None => import(callee).is_some_and(
            |import| matches!(import.name, ImportName::Named(name) if CAMPAIGNS.contains(&name)),
        ),
    }
}

const HINT: &str = "whose histories reach a state only when the seed draws it: register generated histories with `oracleProperty`, whose constructed histories build each required state";
