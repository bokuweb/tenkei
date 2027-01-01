//! Which test function an expression is. Every oracle rule asks this, so the rules agree
//! on what a test is. The analysis follows `registration.js` of
//! `@tanstack/eslint-plugin-oracles` (MIT, Kyle Mathews).

use std::rc::Rc;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, CallExpression, ObjectPattern, VariableDeclarator},
};
use oxc_span::Span;
use oxc_syntax::{operator::AssignmentOperator, symbol::SymbolId};

use super::{
    session::{Export, Memo, Session},
    sources::{ASSUMED, GLOBALS, Role, Source, Table},
    syntax::{Definition, ImportName, Module, Node, identifier, is_function, is_string_like},
};

pub(super) const DISABLING: &[&str] = &["fixme", "ignore", "skip", "todo"];
/// The members that switch a test off under a condition.
pub(super) const CONDITIONAL: &[&str] = &["if", "runIf", "skipIf", "todoIf"];
const REGISTERING: &[&str] = &[
    "only",
    "concurrent",
    "concurrentIf",
    "describe",
    "each",
    "effect",
    "expectFailure",
    "fail",
    "failing",
    "failingIf",
    "fails",
    "for",
    "live",
    "parallel",
    "prop",
    "scopedLive",
    "sequential",
    "serial",
    "serialIf",
    "shuffle",
    // These return a test function with fixtures.
    "extend",
    "override",
    "scoped",
];
/// The shared helpers that return a test function or its `skip` form.
const SELECTION: &[&str] = &["oracleCalibrationTest", "oracleReplayTest"];
const SUITE_ROOTS: &[&str] = &["describe", "suite"];

pub(super) fn is_alias_modifier(name: &str) -> bool {
    name == "only" || DISABLING.contains(&name) || CONDITIONAL.contains(&name)
}

fn is_test_member(name: &str) -> bool {
    REGISTERING.contains(&name) || DISABLING.contains(&name) || CONDITIONAL.contains(&name)
}

#[derive(Clone)]
pub(super) struct TestFunction<'a> {
    pub root: &'a str,
    pub members: Vec<&'a str>,
    /// How many of the first members another module wrote.
    foreign: usize,
    /// Where the members that the expression itself spells start.
    own: usize,
    untitled: bool,
    pub annotates: bool,
}

impl<'a> TestFunction<'a> {
    fn new(root: &'a str, carried: Option<&'static str>, table: &Table<'_>) -> Self {
        let members: Vec<&str> = carried.into_iter().collect();
        Self {
            root,
            foreign: members.len(),
            own: members.len(),
            members,
            untitled: table.untitled,
            annotates: table.annotates,
        }
    }

    pub fn own(&self) -> &[&'a str] {
        &self.members[self.own..]
    }

    pub fn foreign(&self) -> &[&'a str] {
        &self.members[..self.foreign]
    }

    pub fn is_suite(&self) -> bool {
        SUITE_ROOTS.contains(&self.root)
    }

    /// Whether every member keeps a call a registration. Playwright's `test.info()` does not.
    pub fn registers(&self) -> bool {
        self.members.iter().all(|name| is_test_member(name))
    }
}

/// An import, as the file that wrote it names it.
#[derive(Clone, Copy)]
pub(super) struct Site<'a> {
    /// The file that has the import.
    pub file: &'a str,
    pub span: Span,
    /// The local name, or the object that holds the export.
    local: Option<&'a str>,
    namespace: bool,
}

/// An export of a package that no table classifies.
#[derive(Clone)]
pub(super) struct Unknown<'a> {
    pub source: &'a str,
    name: &'a str,
    pub site: Option<Site<'a>>,
    members: Vec<&'a str>,
}

impl Unknown<'_> {
    /// The name that the file wrote for the export.
    pub fn bound_name(&self) -> String {
        match self.site {
            Some(Site {
                local: Some(local),
                namespace,
                ..
            }) if namespace => format!("{local}.{}", self.name),
            Some(Site {
                local: Some(local), ..
            }) => local.into(),
            _ => self.name.into(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Imported<'a> {
    from: &'a str,
    source: &'a str,
    site: Option<Site<'a>>,
    /// A `require`, whose call is a call of the default export.
    required: bool,
}

#[derive(Clone)]
pub(super) enum Value<'a> {
    Test(TestFunction<'a>),
    Table(&'a Table<'a>),
    Module(Imported<'a>),
    /// A function whose call returns the role.
    Factory(Role<'a>, &'a Table<'a>),
    Unknown(Unknown<'a>),
}

fn role_value<'a>(role: Role<'a>, name: &'a str, table: &'a Table<'a>) -> Value<'a> {
    match role {
        Role::Test(carried) => {
            let root = match name {
                "it" | "test" | "bench" => name,
                _ => "test",
            };
            Value::Test(TestFunction::new(root, carried, table))
        }
        Role::Suite(carried) => {
            let root = if SUITE_ROOTS.contains(&name) {
                name
            } else {
                "describe"
            };
            Value::Test(TestFunction::new(root, carried, table))
        }
        Role::Factory(role) => Value::Factory(*role, table),
        Role::Namespace(table) => Value::Table(table),
    }
}

/// Of the values that an expression may have, the one that the rules judge. A branch that
/// may be a test function makes the expression one.
fn pick<'a>(values: impl IntoIterator<Item = Option<Value<'a>>>) -> Option<Value<'a>> {
    let rank = |value: &Value<'_>| match value {
        Value::Test(test) if !test.is_suite() => 0,
        Value::Test(_) => 1,
        Value::Unknown(_) => 2,
        _ => 3,
    };
    values.into_iter().flatten().min_by_key(rank)
}

/// The test functions that the expressions of one module are.
#[derive(Clone)]
pub(super) struct Values<'s, 'a> {
    pub module: Rc<Module<'a>>,
    pub session: &'s Session<'a>,
}

impl<'s, 'a> Values<'s, 'a> {
    pub fn new(module: Rc<Module<'a>>, session: &'s Session<'a>) -> Self {
        Self { module, session }
    }

    /// The test function that `node` is, or whose call `node` is.
    pub fn test(&self, node: Node<'a>) -> Option<TestFunction<'a>> {
        match self.callable(self.value(node, &mut Vec::new())?) {
            Value::Test(test) => Some(test),
            _ => None,
        }
    }

    fn unknown(&self, node: Node<'a>) -> Option<Unknown<'a>> {
        match self.value(node, &mut Vec::new())? {
            Value::Unknown(unknown) => Some(unknown),
            _ => None,
        }
    }

    /// What a call of `value` calls: for a `require`, the module's default export.
    fn callable(&self, value: Value<'a>) -> Value<'a> {
        self.default_export(&value).unwrap_or(value)
    }

    fn default_export(&self, value: &Value<'a>) -> Option<Value<'a>> {
        match value {
            Value::Module(at) if at.required => {
                self.imported(at.from, at.source, "default", at.site)
            }
            _ => None,
        }
    }

    fn call_result(&self, value: Value<'a>) -> Option<Value<'a>> {
        match self.callable(value) {
            Value::Factory(role, table) => Some(role_value(role, "", table)),
            called @ (Value::Test(_) | Value::Unknown(_)) => Some(called),
            _ => None,
        }
    }

    fn member_of(&self, value: Value<'a>, name: &'a str) -> Option<Value<'a>> {
        match value {
            Value::Table(table) => table.role(name).map(|role| role_value(role, name, table)),
            Value::Module(ref at) => {
                self.imported(at.from, at.source, name, at.site)
                    .or_else(|| {
                        let default = self.default_export(&value)?;
                        self.member_of(default, name)
                    })
            }
            Value::Factory(..) => None,
            Value::Test(mut test) => {
                test.members.push(name);
                Some(Value::Test(test))
            }
            Value::Unknown(mut unknown) => {
                unknown.members.push(name);
                Some(Value::Unknown(unknown))
            }
        }
    }

    fn value(&self, node: Node<'a>, seen: &mut Vec<SymbolId>) -> Option<Value<'a>> {
        let module = &self.module;
        if let Some(inner) = module.operand(node) {
            return self.value(inner, seen);
        }
        if let Some(member) = module.member(node) {
            let object = self.value(member.object, seen)?;
            return self.member_of(object, member.name()?);
        }
        match node {
            AstKind::ConditionalExpression(at) => pick([
                self.value(module.node(&at.consequent), seen),
                self.value(module.node(&at.alternate), seen),
            ]),
            AstKind::LogicalExpression(at) => pick([
                self.value(module.node(&at.left), seen),
                self.value(module.node(&at.right), seen),
            ]),
            AstKind::TaggedTemplateExpression(at) => {
                self.call_result(self.value(module.node(&at.tag), seen)?)
            }
            AstKind::AssignmentExpression(at) if at.operator == AssignmentOperator::Assign => {
                self.value(module.node(&at.right), seen)
            }
            AstKind::CallExpression(at) => {
                if let Some(test) = selected(module, at) {
                    return self.value(test, seen);
                }
                if let Some(source) = self.required(at) {
                    let site = Site {
                        file: module.file,
                        span: at.span,
                        local: required_name(module, node),
                        namespace: true,
                    };
                    return self.namespace(source, Some(site), true);
                }
                self.call_result(self.value(module.node(&at.callee), seen)?)
            }
            AstKind::IdentifierReference(at) => match module.find(node, at.name.as_str()) {
                Some(symbol) => self.variable(symbol, seen),
                None => GLOBALS
                    .role(at.name.as_str())
                    .map(|role| role_value(role, at.name.as_str(), &GLOBALS)),
            },
            _ => None,
        }
    }

    /// The module that `require("...")` names.
    fn required(&self, call: &'a CallExpression<'a>) -> Option<&'a str> {
        let callee = self.module.node(&call.callee);
        if identifier(callee) != Some("require") || self.module.find(callee, "require").is_some() {
            return None;
        }
        match self.module.arguments(call)[..] {
            [AstKind::StringLiteral(source)] => source.value.as_str(),
            _ => None,
        }
    }

    /// What a variable holds: its import, or what its declaration and assignments give.
    fn variable(&self, symbol: SymbolId, seen: &mut Vec<SymbolId>) -> Option<Value<'a>> {
        if seen.contains(&symbol) {
            return None;
        }
        seen.push(symbol);
        let declarator = match self.module.defined(symbol) {
            Definition::Import(import) => {
                let site = Site {
                    file: self.module.file,
                    span: import.span,
                    local: Some(import.local),
                    namespace: import.name == ImportName::Namespace,
                };
                let name = match import.name {
                    ImportName::Namespace => {
                        return self.namespace(import.source, Some(site), false);
                    }
                    ImportName::Default => "default",
                    ImportName::Named(name) => name,
                };
                return self.imported(self.module.file, import.source, name, Some(site));
            }
            Definition::Variable(declarator) => declarator,
            _ => return None,
        };
        let initial = self.initial(symbol, declarator, seen);
        let assigned: Vec<_> = self
            .module
            .scoping()
            .get_resolved_references(symbol)
            .collect();
        let assigned = assigned.into_iter().filter_map(|reference| {
            if !reference.is_write() {
                return None;
            }
            let target = reference.node_id();
            let node = self.module.at(target);
            match self.module.parent(node) {
                AstKind::AssignmentExpression(at)
                    if at.operator == AssignmentOperator::Assign && at.left.node_id() == target =>
                {
                    self.value(self.module.node(&at.right), seen)
                }
                _ => None,
            }
        });
        let mut value = pick(std::iter::once(initial).chain(assigned.map(Some)))?;
        if let Value::Test(test) = &mut value {
            test.own = test.members.len();
        }
        Some(value)
    }

    fn initial(
        &self,
        symbol: SymbolId,
        declarator: &'a VariableDeclarator<'a>,
        seen: &mut Vec<SymbolId>,
    ) -> Option<Value<'a>> {
        let init = self.module.node(declarator.init.as_ref()?);
        match &declarator.id {
            BindingPattern::BindingIdentifier(_) => self.value(init, seen),
            BindingPattern::ObjectPattern(pattern) => {
                let name = self.pattern_key(pattern, symbol)?;
                self.member_of(self.value(init, seen)?, name)
            }
            _ => None,
        }
    }

    /// The property that an object pattern reads into a variable.
    fn pattern_key(&self, pattern: &'a ObjectPattern<'a>, symbol: SymbolId) -> Option<&'a str> {
        let binds = |value: &BindingPattern<'a>| {
            let value = match value {
                BindingPattern::AssignmentPattern(at) => &at.left,
                _ => value,
            };
            matches!(value, BindingPattern::BindingIdentifier(id) if id.symbol_id.get() == Some(symbol))
        };
        let property = pattern.properties.iter().find(|at| binds(&at.value))?;
        match self.module.node(&property.key) {
            AstKind::IdentifierName(name) => Some(name.name.as_str()),
            AstKind::StringLiteral(name) if property.key.is_expression() => name.value.as_str(),
            _ => None,
        }
    }

    fn namespace(
        &self,
        source: &'a str,
        site: Option<Site<'a>>,
        required: bool,
    ) -> Option<Value<'a>> {
        let from = self.module.file;
        if source.starts_with('.') {
            self.session.file(from, source)?;
        }
        Some(Value::Module(Imported {
            from,
            source,
            site,
            required,
        }))
    }

    /// The export `name` of `source`, which the file `from` imports at `site`.
    fn imported(
        &self,
        from: &'a str,
        source: &'a str,
        name: &'a str,
        site: Option<Site<'a>>,
    ) -> Option<Value<'a>> {
        let session = self.session;
        if let Some(package) = session.package(from, source) {
            return self.imported(from, package, name, site);
        }
        match session.classify(source) {
            Source::NoTests => return None,
            Source::Tests(table) => {
                return table.role(name).map(|role| role_value(role, name, table));
            }
            Source::Unknown => {}
        }
        let Some(file) = session.file(from, source) else {
            if session.sources.assume_tests && !source.starts_with('.') {
                return ASSUMED
                    .role(name)
                    .map(|role| role_value(role, name, &ASSUMED));
            }
            return (!source.starts_with('.')).then(|| {
                Value::Unknown(Unknown {
                    source,
                    name,
                    site,
                    members: Vec::new(),
                })
            });
        };
        let value = Memo::once(&session.values, (file, name), || {
            exported(session, file, name)
        })?;
        Some(match value {
            Value::Test(mut test) => {
                test.own = test.members.len();
                test.foreign = test.members.len();
                Value::Test(test)
            }
            Value::Unknown(unknown) => Value::Unknown(Unknown { site, ..unknown }),
            value => value,
        })
    }

    /// The test that a call registers, or nothing for a suite and any other call.
    pub fn registration(&self, call: &'a CallExpression<'a>) -> Option<Registration<'a>> {
        if self.is_curried(call) {
            return None;
        }
        let test = self.test(self.module.node(&call.callee))?;
        if test.is_suite() || test.members.contains(&"describe") || !test.registers() {
            return None;
        }
        let arguments = self.module.arguments(call);
        let (first, rest) = arguments.split_first()?;
        // The first argument is a title, unless the framework takes the body alone.
        let body = self
            .registration_body(rest)
            .or_else(|| (test.untitled && self.is_function_value(*first)).then_some(*first))?;
        Some(Registration {
            body,
            todo: test.members.contains(&"todo"),
        })
    }

    /// Whether a call's result is called. `it.each(table)` registers nothing by itself.
    pub fn is_curried(&self, call: &'a CallExpression<'a>) -> bool {
        let node = self.module.node(call);
        matches!(self.module.parent(node), AstKind::CallExpression(parent)
            if parent.callee.node_id() == call.node_id())
    }

    /// The unknown source that a call would register a test through: a title first, then a
    /// function, as in every framework.
    pub fn unknown_registration(&self, call: &'a CallExpression<'a>) -> Option<Unknown<'a>> {
        if self.is_curried(call) {
            return None;
        }
        let unknown = self.unknown(self.module.node(&call.callee))?;
        let arguments = self.module.arguments(call);
        let (title, rest) = arguments.split_first()?;
        (is_string_like(*title)
            && unknown.members.iter().all(|name| is_test_member(name))
            && rest
                .iter()
                .any(|argument| self.is_function_value(*argument)))
        .then_some(unknown)
    }

    fn is_function_value(&self, argument: Node<'a>) -> bool {
        self.module.function(argument).is_some()
    }

    /// The argument that a registration runs: a function wherever it is, then an expression
    /// that may give one. Options are a body only when nothing else can be.
    fn registration_body(&self, arguments: &[Node<'a>]) -> Option<Node<'a>> {
        let is_name = |node: &Node<'a>| identifier(*node).is_some();
        let find = |test: &dyn Fn(&Node<'a>) -> bool| arguments.iter().find(|at| test(at)).copied();
        find(&|at| is_function(*at))
            .or_else(|| find(&|at| is_name(at) && self.may_be_function(*at)))
            .or_else(|| find(&|at| !is_name(at) && !is_plain_value(*at)))
            .or_else(|| find(&is_name))
    }

    fn may_be_function(&self, name: Node<'a>) -> bool {
        match self.module.definition_of(name) {
            Some(Definition::Variable(at)) => at
                .init
                .as_ref()
                .is_some_and(|init| !is_plain_value(self.module.node(init))),
            definition => definition.is_some(),
        }
    }
}

pub(super) struct Registration<'a> {
    pub body: Node<'a>,
    pub todo: bool,
}

fn is_plain_value(node: Node<'_>) -> bool {
    node.is_literal()
        || matches!(
            node,
            AstKind::ObjectExpression(_)
                | AstKind::ArrayExpression(_)
                | AstKind::TemplateLiteral(_)
        )
}

/// The test function that a selection helper's call returns: `oracleReplayTest(it)` is `it`
/// or `it.skip`.
pub(super) fn selected<'a>(module: &Module<'a>, call: &'a CallExpression<'a>) -> Option<Node<'a>> {
    let name = identifier(module.node(&call.callee))?;
    SELECTION
        .contains(&name)
        .then(|| call.arguments.first().map(|first| module.node(first)))?
}

/// The variable that holds a `require`'s module.
fn required_name<'a>(module: &Module<'a>, call: Node<'a>) -> Option<&'a str> {
    match module.parent(call) {
        AstKind::VariableDeclarator(at) => match &at.id {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// What a module of the project exports as `name`, through its re-exports.
fn exported<'a>(session: &Session<'a>, file: &'a str, name: &'a str) -> Option<Value<'a>> {
    let loaded = session.load(file)?;
    let values = Values::new(loaded.module.clone(), session);
    match loaded.exports.get(name) {
        Some(Export::Variable(symbol)) => values.variable(*symbol, &mut Vec::new()),
        Some(Export::Node(node)) => values.value(*node, &mut Vec::new()),
        Some(Export::Namespace(source)) => values.namespace(source, None, false),
        Some(Export::From { source, name }) => values.imported(file, source, name, None),
        None if name == "default" => None,
        None => loaded
            .exports
            .stars
            .iter()
            .find_map(|source| values.imported(file, source, name, None)),
    }
}
