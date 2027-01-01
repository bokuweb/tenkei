//! The record that a replay witness module writes. Its `numRuns` is an observation and not
//! an option, as long as nothing but `JSON.stringify` reads the record.

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, ObjectExpression, ObjectPropertyKind, TSType,
        TSTypeAnnotation, TSTypeName,
    },
};
use oxc_syntax::symbol::{SymbolFlags, SymbolId};

use super::syntax::{Definition, Module, Node, identifier, key_name};

const RECORD: &str = "OracleReplayWitness";
const WRITER: &str = "appendWitness";

/// Whether `object` is a record that the module only serializes: a constant of the type
/// `OracleReplayWitness`, or the argument of the module's own `appendWitness`.
pub(super) fn is_serialized<'a>(
    module: &Module<'a>,
    object: &'a ObjectExpression<'a>,
    node: Node<'a>,
) -> bool {
    is_plain(object) && (is_written(module, node) || is_declared(module, node))
}

/// A spread, an accessor or a method could run code when the record is serialized.
fn is_plain(object: &ObjectExpression<'_>) -> bool {
    object.properties.iter().all(|property| {
        matches!(property, ObjectPropertyKind::ObjectProperty(at)
            if matches!(key_name(&at.key), Some("property" | "seed" | "path" | "numRuns" | "failed")))
    })
}

fn is_record(annotation: Option<&TSTypeAnnotation<'_>>) -> bool {
    matches!(annotation.map(|at| &at.type_annotation), Some(TSType::TSTypeReference(at))
        if matches!(&at.type_name, TSTypeName::IdentifierReference(name) if name.name == RECORD))
}

fn is_declared<'a>(module: &Module<'a>, object: Node<'a>) -> bool {
    let parent = module.parent(object);
    let AstKind::VariableDeclarator(at) = parent else {
        return false;
    };
    let BindingPattern::BindingIdentifier(name) = &at.id else {
        return false;
    };
    is_record(at.type_annotation.as_deref())
        && !matches!(
            module.parent(module.parent(parent)),
            AstKind::ExportDeclaration(_)
        )
        && is_only_serialized(module, name.symbol_id())
}

fn is_written<'a>(module: &Module<'a>, object: Node<'a>) -> bool {
    let parent = module.parent(object);
    let AstKind::CallExpression(call) = parent else {
        return false;
    };
    let is_record_argument =
        call.arguments.len() == 2 && call.arguments[1].node_id() == object.node_id();
    if call.optional || !is_record_argument || identifier(module.node(&call.callee)) != Some(WRITER)
    {
        return false;
    }
    let Some(symbol) = module.find(parent, WRITER) else {
        return false;
    };
    let Definition::Function(AstKind::Function(writer)) = module.defined(symbol) else {
        return false;
    };
    let Some(record) = writer.params.items.get(1) else {
        return false;
    };
    let BindingPattern::BindingIdentifier(name) = &record.pattern else {
        return false;
    };
    module.scoping().symbol_redeclarations(symbol).is_empty()
        && record.initializer.is_none()
        && is_record(record.type_annotation.as_deref())
        && is_only_serialized(module, name.symbol_id())
}

/// Whether the record has a use, and each one is the only argument of `JSON.stringify`.
fn is_only_serialized(module: &Module<'_>, record: SymbolId) -> bool {
    let mut uses = module
        .scoping()
        .get_resolved_references(record)
        .filter(|reference| reference.flags().is_value())
        .peekable();
    module.scoping().symbol_redeclarations(record).is_empty()
        && uses.peek().is_some()
        && uses.all(|reference| {
            let name = module.at(reference.node_id());
            reference.flags().is_read_only()
                && matches!(module.parent(name), AstKind::CallExpression(call)
                    if call.arguments.len() == 1
                        && call.arguments[0].node_id() == name.node_id()
                        && is_stringify(module, call))
        })
}

fn is_stringify<'a>(module: &Module<'a>, call: &'a CallExpression<'a>) -> bool {
    let AstKind::StaticMemberExpression(callee) = module.node(&call.callee) else {
        return false;
    };
    let scoping = module.scoping();
    !call.optional
        && !callee.optional
        && callee.property.name == "stringify"
        && identifier(module.node(&callee.object)) == Some("JSON")
        // A type of that name hides nothing at run time.
        && !scoping
            .scope_ancestors(module.scope(module.node(call)))
            .filter_map(|scope| scoping.get_binding(scope, "JSON".into()))
            .any(|symbol| {
                scoping.symbol_flags(symbol).intersects(
                    SymbolFlags::Value | SymbolFlags::Function | SymbolFlags::Import | SymbolFlags::NamespaceModule,
                )
            })
}
