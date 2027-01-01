//! `oracle/no-unit-test`: an oracle file registers its tests only through `oracleProperty`.

use oxc_ast::{
    AstKind,
    ast::{CallExpression, ObjectExpression, ObjectPropertyKind},
};

use super::{
    Report,
    frameworks::{is_entry, is_runner_call, is_tenkei_entry},
    session::{Export, Loaded, Memo, Session},
    sources::Source,
    syntax::{Definition, ImportName, Module, Node, identifier, is_function},
    values::{Unknown, Values},
};

const RULE: &str = "no-unit-test";

/// How a function of another module registers tests.
#[derive(Clone)]
pub(super) enum Shape<'a> {
    /// It registers a body that it writes itself.
    Own,
    /// It registers the body that its caller passes.
    Parameter,
    /// It may register a test through a package that no table classifies.
    Unknown { name: String, source: &'a str },
}

/// The export that an identifier or a namespace member names.
struct Target<'a> {
    source: &'a str,
    name: &'a str,
}

/// The name of a file without its directory.
pub(super) fn base_name(file: &str) -> &str {
    file.rsplit(['/', '\\']).next().unwrap_or(file)
}

/// Whether lint reads a module as an oracle file of its own.
fn is_linted_alone(file: &str) -> bool {
    let name = base_name(file);
    name.contains("oracle") && !name.starts_with("oracle-")
}

/// Whether a file is the framework's `oracle-property` module, or a project's shim of it.
fn is_framework_file(file: &str) -> bool {
    base_name(file)
        .strip_prefix("oracle-property.")
        .is_some_and(|extension| {
            let extension = extension.strip_suffix('x').unwrap_or(extension);
            matches!(extension, "js" | "ts" | "cjs" | "mjs" | "cts" | "mts")
        })
}

pub(super) fn check<'a>(values: &Values<'_, 'a>, report: &mut Report<'a>) {
    let module = &*values.module;
    let mut reported = Vec::new();
    // The shared machinery's tests check the machinery, so only their sources are judged.
    let machinery = base_name(module.file).starts_with("oracle-");
    for node in module.nodes() {
        let AstKind::CallExpression(call) = node else {
            continue;
        };
        if values.is_curried(call) || is_runner(module, node) {
            continue;
        }
        if !machinery {
            if let Some(complete) = oracle_property(values, call) {
                if !complete {
                    report.add(RULE, "incompleteProperty", node, INCOMPLETE);
                }
                continue;
            }
            match helper_shape(values, call) {
                Some(Shape::Own) => {
                    report.add(RULE, "importedRegistration", node, IMPORTED);
                    continue;
                }
                Some(Shape::Parameter) => {
                    report.add(RULE, "unitTest", node, UNIT_TEST);
                    continue;
                }
                Some(Shape::Unknown { name, source }) => {
                    report.add(RULE, "unknownTestSource", node, unknown(&name, source));
                    continue;
                }
                None => {}
            }
        }
        match values.registration(call) {
            None => unknown_source(values, call, &mut reported, report),
            Some(_) if machinery => {}
            Some(test) if module.is_empty_function(test.body) && test.todo => {
                report.add(RULE, "emptyTodo", node, EMPTY_TODO);
            }
            Some(test) if module.is_empty_function(test.body) => {
                report.add(RULE, "emptyTest", node, EMPTY_TEST);
            }
            Some(_) => report.add(RULE, "unitTest", node, UNIT_TEST),
        }
    }
}

/// Whether a call stands in the argument of `setOracleTest`.
fn is_runner<'a>(module: &Module<'a>, call: Node<'a>) -> bool {
    let mut node = call;
    while !matches!(node, AstKind::Program(_)) {
        if is_runner_call(module, node) {
            return true;
        }
        node = module.parent(node);
    }
    false
}

/// Reports each import of an unclassified package once, where the file imports it.
fn unknown_source<'a>(
    values: &Values<'_, 'a>,
    call: &'a CallExpression<'a>,
    reported: &mut Vec<Option<u32>>,
    report: &mut Report<'a>,
) {
    let Some(found) = values.unknown_registration(call) else {
        return;
    };
    let site = found
        .site
        .filter(|site| site.file == values.module.file)
        .map(|site| site.span);
    let start = site.map(|site| site.start);
    if reported.contains(&start) {
        return;
    }
    reported.push(start);
    report.add(
        RULE,
        "unknownTestSource",
        site.unwrap_or(call.span),
        unknown(&found.bound_name(), found.source),
    );
}

fn target<'a>(module: &Module<'a>, callee: Node<'a>) -> Option<Target<'a>> {
    if let Some(member) = module.member(callee) {
        return match module.definition_of(member.object)? {
            Definition::Import(import) if import.name == ImportName::Namespace => Some(Target {
                source: import.source,
                name: member.dot()?,
            }),
            _ => None,
        };
    }
    match module.definition_of(callee)? {
        Definition::Import(import) => import_target(import.source, import.name),
        _ => None,
    }
}

fn import_target<'a>(source: &'a str, name: ImportName<'a>) -> Option<Target<'a>> {
    let name = match name {
        ImportName::Named(name) => name,
        ImportName::Default => "default",
        ImportName::Namespace => return None,
    };
    Some(Target { source, name })
}

/// Whether a call of the framework's `oracleProperty` shows its check, or nothing for any
/// other call.
fn oracle_property<'a>(values: &Values<'_, 'a>, call: &'a CallExpression<'a>) -> Option<bool> {
    let module = &*values.module;
    let target = target(module, module.node(&call.callee))?;
    if target.name != "oracleProperty" {
        return None;
    }
    let framework = is_entry(target.source)
        || values
            .session
            .file(module.file, target.source)
            .is_some_and(is_framework_file);
    framework.then(|| {
        matches!(call.arguments.first().map(|options| module.node(options)),
            Some(AstKind::ObjectExpression(options))
                if module.option(options, "check").is_some() || spreads_checks(module, options))
    })
}

/// Whether the options spread the parts that one of Tenkei's helpers makes, as
/// `...await quintChecks(...)` does.
fn spreads_checks<'a>(module: &Module<'a>, options: &'a ObjectExpression<'a>) -> bool {
    options.properties.iter().any(|property| {
        matches!(property, ObjectPropertyKind::SpreadProperty(spread)
            if is_tenkei_call(module, module.node(&spread.argument)))
    })
}

fn is_tenkei_call<'a>(module: &Module<'a>, node: Node<'a>) -> bool {
    match node {
        AstKind::AwaitExpression(at) => is_tenkei_call(module, module.node(&at.argument)),
        AstKind::CallExpression(at) => target(module, module.node(&at.callee))
            .is_some_and(|target| is_tenkei_entry(target.source)),
        // A name may hold the result, or a part of it that a pattern takes.
        _ => module.constant(node).is_some_and(|init| {
            matches!(
                init,
                AstKind::AwaitExpression(_) | AstKind::CallExpression(_)
            ) && is_tenkei_call(module, init)
        }),
    }
}

/// How the imported helper that a call reaches, under any curried calls, registers tests.
fn helper_shape<'a>(values: &Values<'_, 'a>, call: &'a CallExpression<'a>) -> Option<Shape<'a>> {
    let module = &*values.module;
    let mut callee = module.node(&call.callee);
    while let AstKind::CallExpression(inner) = callee {
        callee = module.node(&inner.callee);
    }
    let target = target(module, callee)?;
    let file = values.session.file(module.file, target.source)?;
    if is_linted_alone(file) {
        return None;
    }
    imported_shape(values.session, module.file, &target)
}

fn imported_shape<'a>(
    session: &Session<'a>,
    from: &'a str,
    target: &Target<'a>,
) -> Option<Shape<'a>> {
    if !matches!(session.sources.classify(target.source), Source::Unknown) {
        return None;
    }
    let file = session.file(from, target.source)?;
    Memo::once(&session.shapes, (file, target.name), || {
        exported_shape(session, file, target.name)
    })
}

fn exported_shape<'a>(session: &Session<'a>, file: &'a str, name: &'a str) -> Option<Shape<'a>> {
    let loaded = session.load(file)?;
    let follow = |source, name| imported_shape(session, file, &Target { source, name });
    match loaded.exports.get(name) {
        Some(Export::Variable(symbol)) => match loaded.module.defined(*symbol) {
            Definition::Function(function) => body_shape(session, &loaded, function),
            Definition::Variable(at) => {
                let init = loaded.module.node(at.init.as_ref()?);
                is_function(init).then(|| body_shape(session, &loaded, init))?
            }
            Definition::Import(import) => {
                let target = import_target(import.source, import.name)?;
                follow(target.source, target.name)
            }
            _ => None,
        },
        Some(Export::Node(node)) => {
            is_function(*node).then(|| body_shape(session, &loaded, *node))?
        }
        Some(Export::From { source, name }) => follow(source, name),
        Some(Export::Namespace(_)) => None,
        None if name == "default" => None,
        None => loaded
            .exports
            .stars
            .iter()
            .find_map(|source| follow(source, name)),
    }
}

/// The registrations that a helper's body writes. It asks only which callees are test
/// functions, so it reads no other helper's body.
fn body_shape<'a>(
    session: &Session<'a>,
    loaded: &Loaded<'a>,
    function: Node<'a>,
) -> Option<Shape<'a>> {
    let values = Values::new(loaded.module.clone(), session);
    let mut shape = None;
    for node in values.module.descendants(function) {
        let AstKind::CallExpression(call) = node else {
            continue;
        };
        match values.registration(call) {
            Some(test) if is_passed_in(&values.module, test.body, function) => {
                shape = Some(Shape::Parameter);
            }
            Some(_) => return Some(Shape::Own),
            None if shape.is_none() => {
                let named = |found: Unknown<'a>| Shape::Unknown {
                    name: found.bound_name(),
                    source: found.source,
                };
                shape = values.unknown_registration(call).map(named);
            }
            None => {}
        }
    }
    shape
}

/// Whether the caller of `function` passes a registration's body: the body is a parameter
/// of `function` or of a function in it, or a wrapper that calls one.
fn is_passed_in<'a>(module: &Module<'a>, body: Node<'a>, function: Node<'a>) -> bool {
    let is_parameter = |name: Node<'a>| {
        let Some(Definition::Parameter {
            function: owner, ..
        }) = module.definition_of(name)
        else {
            return false;
        };
        let mut node = owner;
        loop {
            // A parameter of the wrapper itself, or of a function around `function`.
            if node.node_id() == body.node_id() || matches!(node, AstKind::Program(_)) {
                return false;
            }
            if node.node_id() == function.node_id() {
                return true;
            }
            node = module.parent(node);
        }
    };
    if identifier(body).is_some() {
        return is_parameter(body);
    }
    is_function(body)
        && module.descendants(body).any(|node| {
            matches!(node, AstKind::CallExpression(call)
                if is_parameter(module.node(&call.callee)))
        })
}

const UNIT_TEST: &str = "an oracle file registers its tests only through oracleProperty: put a fixed history in `histories`, a calibration in `calibrations` and a reach check in the declared states, or move this test to an ordinary test file";
const EMPTY_TEST: &str =
    "this test's body is empty, so it checks nothing: remove it, or use `it.todo`";
const EMPTY_TODO: &str = "`it.todo` takes no body: remove the body";
const INCOMPLETE: &str = "this oracleProperty call does not pass an object literal with a `check`: pass its options inline as `oracleProperty({ id, law, histories, driver, model, check })`";
const IMPORTED: &str = "this helper registers tests of its own, which an oracle file must not: register them from an ordinary test file";

fn unknown(name: &str, source: &str) -> String {
    format!(
        "`{name}` from `{source}` may be a test function: pass `--test-package {source}=<framework or export:test>` or `--non-test-package {source}`"
    )
}
