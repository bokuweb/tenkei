//! `oracle/no-disabled`: an oracle test that stops running while the suite still passes.

use oxc_ast::{
    AstKind,
    ast::{ArrayExpression, ObjectExpression, Statement},
};
use oxc_span::GetSpan;
use oxc_syntax::{node::NodeId, operator::UnaryOperator};

use super::{
    Report, Settings,
    frameworks::{fixed_seed_call, is_replay_condition, is_runner_call},
    syntax::{Definition, Module, Node, identifier, is_string_like, key_name, number, runs_when},
    values::{CONDITIONAL, DISABLING, TestFunction, Values, is_alias_modifier, selected},
    witness::is_serialized,
};

const RULE: &str = "no-disabled";
const RUN_HELPERS: &[&str] = &[
    "oraclePropertyOptions",
    "oracleRandomParameters",
    "oracleRuns",
];
const REPLAY_SUFFIXES: &[&str] = &["_PATH", "_PROPERTY", "_RUNS", "_SEED", "_UNIT"];

/// A condition, and the value that it needs for the test to register.
struct Guard<'a> {
    test: Node<'a>,
    registers_when: Option<bool>,
}

/// The identifier at the root of a callee such as `it.skip.prop(...)`, and the members
/// read on it. A selection helper's call stands for its argument.
fn chain<'a>(module: &Module<'a>, callee: Node<'a>) -> (Option<&'a str>, Vec<&'a str>) {
    let mut names = Vec::new();
    let mut node = callee;
    loop {
        node = if let Some(member) = module.member(node) {
            names.extend(member.word());
            member.object
        } else if let AstKind::CallExpression(call) = node {
            selected(module, call).unwrap_or_else(|| module.node(&call.callee))
        } else {
            names.reverse();
            return (identifier(node), names);
        };
    }
}

/// The calls of members in a callee chain, from the outermost: `each` with its table in
/// `it.each(table)`.
fn member_calls<'a>(module: &Module<'a>, callee: Node<'a>) -> Vec<(&'a str, Vec<Node<'a>>)> {
    let mut calls = Vec::new();
    let mut node = callee;
    loop {
        node = match (module.member(node), node) {
            (Some(member), _) => member.object,
            (_, AstKind::CallExpression(call)) => {
                let callee = module.node(&call.callee);
                if let Some(name) = module.member(callee).and_then(|member| member.word()) {
                    calls.push((name, module.arguments(call)));
                }
                callee
            }
            _ => return calls,
        };
    }
}

/// Whether a statement always returns. A `throw` fails the run loudly and `continue`
/// filters a loop's data, so neither guards a registration.
fn returns(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ReturnStatement(_) => true,
        Statement::BlockStatement(block) => block.body.last().is_some_and(returns),
        Statement::IfStatement(branch) => {
            returns(&branch.consequent) && branch.alternate.as_ref().is_some_and(returns)
        }
        _ => false,
    }
}

fn is_empty_array(node: Node<'_>) -> bool {
    matches!(node, AstKind::ArrayExpression(ArrayExpression { elements, .. }) if elements.is_empty())
}

struct Check<'s, 'a> {
    values: &'s Values<'s, 'a>,
    module: &'s Module<'a>,
    settings: &'s Settings,
    implementation: bool,
    /// The values already reported as passed around. The branches of a conditional are one.
    passed: Vec<NodeId>,
}

pub(super) fn check<'a>(values: &Values<'_, 'a>, settings: &Settings, report: &mut Report<'a>) {
    let module = &*values.module;
    let mut check = Check {
        values,
        module,
        settings,
        implementation: settings.implements(module.file),
        passed: Vec::new(),
    };
    for node in module.nodes() {
        match node {
            AstKind::CallExpression(_) => check.call(node, report),
            AstKind::IdentifierReference(_) => check.name(node, report),
            _ if module.member(node).is_some() => check.member(node, report),
            _ => {}
        }
        if !check.implementation {
            check.replay_variables(node, report);
            check.run_count(node, report);
        }
    }
}

impl<'a> Check<'_, 'a> {
    fn call(&mut self, node: Node<'a>, report: &mut Report<'a>) {
        let module = self.module;
        let AstKind::CallExpression(call) = node else {
            return;
        };
        // `fcTest.prop(arbs)(name, fn)` is judged at the outermost call, which has the body.
        if self.values.is_curried(call) {
            return;
        }
        if self.skips_through_context(node) {
            return report.add(RULE, "skip", node, disabled("skip"));
        }
        let callee = module.node(&call.callee);
        let (root, members) = chain(module, callee);
        if members.is_empty() && root.is_some_and(|root| RUN_HELPERS.contains(&root)) {
            if let Some(base) = call.arguments.first().map(|base| module.node(base))
                && self.count(base).is_some_and(is_single_run)
                && !self.has_fixed_history(node)
            {
                report.add(RULE, "singleRun", base, SINGLE_RUN);
            }
            return;
        }
        let Some(test) = self.values.test(callee).filter(TestFunction::registers) else {
            return;
        };
        if let Some(name) = test.own().last().filter(|name| CONDITIONAL.contains(name))
            && self.is_passed(module.outermost_cast(node))
        {
            return report.add(RULE, "alias", node, alias(name));
        }
        let arguments = module.arguments(call);
        let calls = member_calls(module, callee);
        let table = calls.iter().find(|(name, _)| *name == "each");
        let mut guards = self.guards(node, &arguments);
        if let Some(table) = table.and_then(|(_, arguments)| arguments.first()) {
            self.iterable_guards(*table, &mut Vec::new(), &mut guards);
        }
        if !guards.iter().all(|guard| self.keeps_ordinary_run(guard)) {
            return report.add(RULE, "guarded", node, GUARDED);
        }
        let names = || test.foreign().iter().chain(test.own());
        if names().any(|name| *name == "only") {
            return report.add(
                RULE,
                "only",
                callee,
                "`.only` runs only this test, so every other law in the file stops running",
            );
        }
        // A condition that another module wrote is out of sight, so it is no replay selection.
        let condition = calls
            .iter()
            .find(|(name, _)| CONDITIONAL.contains(name))
            .map(|(name, arguments)| (*name, &arguments[..]))
            .or_else(|| {
                let foreign = test
                    .foreign()
                    .iter()
                    .find(|name| CONDITIONAL.contains(name));
                foreign.map(|name| (*name, &[][..]))
            });
        if let Some((name, arguments)) = condition {
            let selects_replay = name == "skipIf"
                && matches!(arguments, [only] if is_replay_condition(module, *only));
            if !selects_replay {
                report.add(
                    RULE,
                    "conditional",
                    node,
                    format!("`.{name}` can switch this test off in ordinary runs: only `.skipIf(oracleReplayRequested())` or `.skipIf(oracleReplaySkips(property))` may do that, to stand a test aside for a replay"),
                );
            }
            return;
        }
        if let Some(name) = names().find(|name| DISABLING.contains(name))
            && self.disables_body(&arguments, test.annotates)
        {
            report.add(RULE, "skip", node, disabled(name));
        }
    }

    /// Whether a call skips the test that it runs in, as `ctx.skip()` does.
    fn skips_through_context(&self, node: Node<'a>) -> bool {
        let AstKind::CallExpression(call) = node else {
            return false;
        };
        let module = self.module;
        let Some((context, "skip")) = module.dotted(module.node(&call.callee)) else {
            return false;
        };
        let Some(Definition::Parameter {
            function,
            index: Some(0),
        }) = module.definition(node, context)
        else {
            return false;
        };
        let AstKind::CallExpression(registration) = module.parent(function) else {
            return false;
        };
        module.node(&registration.callee).node_id() != function.node_id()
            && self
                .values
                .test(module.node(&registration.callee))
                .is_some()
    }

    /// The conditions that decide whether `node` runs: every branch that holds it, and
    /// every earlier `if` in a block around it that returns.
    fn guards(&self, node: Node<'a>, arguments: &[Node<'a>]) -> Vec<Guard<'a>> {
        let module = self.module;
        let mut guards = Vec::new();
        let mut child = node;
        while !matches!(child, AstKind::Program(_)) {
            let parent = module.parent(child);
            let id = child.node_id();
            match parent {
                AstKind::ForOfStatement(at) if at.body.node_id() == id => {
                    self.iterable_guards(module.node(&at.right), &mut Vec::new(), &mut guards);
                }
                AstKind::IfStatement(at) if at.test.node_id() != id => {
                    let (this, other) = if at.consequent.node_id() == id {
                        (&at.consequent, at.alternate.as_ref())
                    } else {
                        let Some(alternate) = &at.alternate else {
                            break;
                        };
                        (alternate, Some(&at.consequent))
                    };
                    if !self.registers_both_ways(node, arguments, this, other) {
                        guards.push(Guard {
                            test: module.node(&at.test),
                            registers_when: Some(at.consequent.node_id() == id),
                        });
                    }
                }
                AstKind::ConditionalExpression(at) if at.test.node_id() != id => {
                    guards.push(Guard {
                        test: module.node(&at.test),
                        registers_when: Some(at.consequent.node_id() == id),
                    });
                }
                AstKind::LogicalExpression(at) if at.right.node_id() == id => guards.push(Guard {
                    test: module.node(&at.left),
                    registers_when: runs_when(at.operator),
                }),
                AstKind::BlockStatement(at) => self.earlier_returns(&at.body, id, &mut guards),
                AstKind::FunctionBody(at) => self.earlier_returns(&at.statements, id, &mut guards),
                AstKind::Program(at) => self.earlier_returns(&at.body, id, &mut guards),
                AstKind::SwitchCase(at) => self.earlier_returns(&at.consequent, id, &mut guards),
                _ => {}
            }
            child = parent;
        }
        guards
    }

    fn earlier_returns(
        &self,
        body: &'a [Statement<'a>],
        child: NodeId,
        guards: &mut Vec<Guard<'a>>,
    ) {
        for statement in body.iter().take_while(|at| at.node_id() != child) {
            if let Statement::IfStatement(at) = statement
                && returns(&at.consequent)
            {
                guards.push(Guard {
                    test: self.module.node(&at.test),
                    registers_when: Some(false),
                });
            }
        }
    }

    /// Whether `if (c) describe(name, register) else register()` registers the same tests
    /// either way.
    fn registers_both_ways(
        &self,
        suite: Node<'a>,
        arguments: &[Node<'a>],
        this: &'a Statement<'a>,
        other: Option<&'a Statement<'a>>,
    ) -> bool {
        let AstKind::CallExpression(call) = suite else {
            return false;
        };
        let [_, callback] = arguments else {
            return false;
        };
        let Some(callback) = identifier(*callback) else {
            return false;
        };
        chain(self.module, self.module.node(&call.callee)).0 == Some("describe")
            && self.sole_expression(this).map(|at| at.node_id()) == Some(suite.node_id())
            && matches!(other.and_then(|other| self.sole_expression(other)),
                Some(AstKind::CallExpression(at)) if at.arguments.is_empty()
                    && identifier(self.module.node(&at.callee)) == Some(callback))
    }

    /// The expression that is all a branch does.
    fn sole_expression(&self, branch: &'a Statement<'a>) -> Option<Node<'a>> {
        let statement = match branch {
            Statement::BlockStatement(block) => match &block.body[..] {
                [only] => only,
                _ => return None,
            },
            _ => branch,
        };
        match statement {
            Statement::ExpressionStatement(at) => Some(self.module.node(&at.expression)),
            _ => None,
        }
    }

    /// The conditions that decide which items a loop's iterable or an `.each` table holds.
    fn iterable_guards(&self, node: Node<'a>, seen: &mut Vec<NodeId>, guards: &mut Vec<Guard<'a>>) {
        if seen.contains(&node.node_id()) {
            return;
        }
        seen.push(node.node_id());
        let module = self.module;
        match node {
            AstKind::IdentifierReference(_) => {
                if let Some(init) = module.constant(node) {
                    self.iterable_guards(init, seen, guards);
                }
            }
            AstKind::ConditionalExpression(at) => {
                let (yes, no) = (module.node(&at.consequent), module.node(&at.alternate));
                if is_empty_array(yes) || is_empty_array(no) {
                    guards.push(Guard {
                        test: module.node(&at.test),
                        registers_when: Some(is_empty_array(no)),
                    });
                }
                self.iterable_guards(yes, seen, guards);
                self.iterable_guards(no, seen, guards);
            }
            AstKind::LogicalExpression(at) => {
                guards.push(Guard {
                    test: module.node(&at.left),
                    registers_when: runs_when(at.operator).filter(|when| *when),
                });
                self.iterable_guards(module.node(&at.right), seen, guards);
            }
            AstKind::CallExpression(at) => {
                let Some(member) = module.member(module.node(&at.callee)) else {
                    return;
                };
                if member.word() != Some("filter") {
                    return;
                }
                if let Some(callback) = at.arguments.first()
                    && module.text(callback.span()).contains("process.env")
                {
                    guards.push(Guard {
                        test: module.node(callback),
                        registers_when: None,
                    });
                }
                self.iterable_guards(member.object, seen, guards);
            }
            _ => {}
        }
    }

    /// Whether a guard holds in every ordinary run, where each replay helper is false.
    fn keeps_ordinary_run(&self, guard: &Guard<'a>) -> bool {
        let Some(when) = guard.registers_when else {
            return false;
        };
        match guard.test {
            AstKind::UnaryExpression(at) if at.operator == UnaryOperator::LogicalNot => {
                when && is_replay_condition(self.module, self.module.node(&at.argument))
            }
            test => !when && is_replay_condition(self.module, test),
        }
    }

    /// Whether a `.skip`, `.todo` or `.fixme` call switches off something that runs.
    /// Playwright's annotations take a condition, a reason, both, or nothing.
    fn disables_body(&self, arguments: &[Node<'a>], annotates: bool) -> bool {
        let Some(first) = arguments.first() else {
            return true;
        };
        match arguments.get(1) {
            None if is_string_like(*first) => annotates,
            Some(body) if !is_string_like(*body) => !self.module.is_empty_function(*body),
            _ => !self.is_browser_condition(*first),
        }
    }

    /// Playwright's `browserName !== "chromium"`: a control that one browser supports.
    fn is_browser_condition(&self, node: Node<'a>) -> bool {
        matches!(node, AstKind::BinaryExpression(at)
            if at.operator.as_str() == "!=="
                && identifier(self.module.node(&at.left)) == Some("browserName")
                && is_string_like(self.module.node(&at.right)))
    }

    /// Whether a test function is assigned, collected, returned, or passed to a call other
    /// than a selection helper.
    fn is_passed(&self, node: Node<'a>) -> bool {
        let id = node.node_id();
        let parent = self.module.parent(node);
        match parent {
            AstKind::VariableDeclarator(at) => {
                at.init.as_ref().is_some_and(|init| init.node_id() == id)
            }
            AstKind::AssignmentExpression(at) => at.right.node_id() == id,
            AstKind::ArrayExpression(_)
            | AstKind::ReturnStatement(_)
            | AstKind::SpreadElement(_)
            | AstKind::LogicalExpression(_) => true,
            AstKind::ObjectProperty(at) => at.value.node_id() == id,
            AstKind::ConditionalExpression(at) => at.test.node_id() != id,
            AstKind::ArrowFunctionExpression(at) => at.body.node_id() == id,
            AstKind::CallExpression(at) => {
                at.arguments.iter().any(|argument| argument.node_id() == id)
                    && selected(self.module, at).map(|test| test.node_id()) != Some(id)
                    && !is_runner_call(self.module, parent)
            }
            _ => false,
        }
    }

    /// Whether `node` is the first test function of the value that it passes.
    fn is_first_passed(&mut self, node: Node<'a>) -> bool {
        let module = self.module;
        let mut value = module.outermost_cast(node);
        loop {
            let parent = module.parent(value);
            match parent {
                AstKind::ConditionalExpression(at) if at.test.node_id() != value.node_id() => {}
                AstKind::LogicalExpression(_) => {}
                _ => break,
            }
            value = module.outermost_cast(parent);
        }
        let first = !self.passed.contains(&value.node_id());
        self.passed.push(value.node_id());
        first
    }

    /// A test function passed by name. A variable is reported where it takes its value.
    fn name(&mut self, node: Node<'a>, report: &mut Report<'a>) {
        if !self.is_passed(self.module.outermost_cast(node)) {
            return;
        }
        if !matches!(
            self.module.definition_of(node),
            None | Some(Definition::Import(_))
        ) {
            return;
        }
        if let Some(test) = self.values.test(node)
            && test.own().is_empty()
            && self.is_first_passed(node)
            && let Some(name) = identifier(node)
        {
            report.add(RULE, "aliasTest", node, alias_test(name));
        }
    }

    fn member(&mut self, node: Node<'a>, report: &mut Report<'a>) {
        let parent = self.module.parent(node);
        let id = node.node_id();
        // A chain is reported once, at its outermost member, when nothing calls it.
        let inner = self
            .module
            .member(parent)
            .is_some_and(|member| member.object.node_id() == id);
        let called = match parent {
            AstKind::CallExpression(at) => at.callee.node_id() == id,
            AstKind::TaggedTemplateExpression(at) => at.tag.node_id() == id,
            _ => false,
        };
        if inner || called {
            return;
        }
        let Some(test) = self.values.test(node) else {
            return;
        };
        if let Some(name) = test.own().iter().find(|name| is_alias_modifier(name)) {
            report.add(RULE, "alias", node, alias(name));
        } else if test.own().is_empty()
            && self.is_passed(self.module.outermost_cast(node))
            && self.is_first_passed(node)
        {
            report.add(RULE, "aliasTest", node, alias_test(test.root));
        }
    }

    /// A replay variable that the shared replay does not read.
    fn replay_variables(&self, node: Node<'a>, report: &mut Report<'a>) {
        let module = self.module;
        let mut read = |at: Node<'a>, name: Option<&'a str>| {
            let Some(name) = name.filter(|name| self.is_private(name)) else {
                return;
            };
            let prefix = &self.settings.env_prefix;
            report.add(
                RULE,
                "replayVariable",
                at,
                format!("`{name}` selects a replay or a run count outside {prefix}_SEED, {prefix}_PATH, {prefix}_PROPERTY and {prefix}_UNIT, so `oracle-replay` cannot set it: take the options from `oraclePropertyOptions` and scale run counts with `oracleRuns`"),
            );
        };
        if let Some(member) = module.member(node)
            && module.is_process_env(member.object)
        {
            read(node, member.name());
        }
        if let AstKind::VariableDeclarator(at) = node
            && let Some(init) = &at.init
            && module.is_process_env(module.node(init))
            && let oxc_ast::ast::BindingPattern::ObjectPattern(pattern) = &at.id
        {
            for property in &pattern.properties {
                read(module.node(property), key_name(&property.key));
            }
        }
    }

    fn is_private(&self, name: &str) -> bool {
        let shared = name
            .strip_prefix(&self.settings.env_prefix)
            .is_some_and(|name| matches!(name, "_SEED" | "_PATH" | "_PROPERTY" | "_UNIT"));
        !shared && REPLAY_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
    }

    /// A literal run count without a fixed history.
    fn run_count(&self, node: Node<'a>, report: &mut Report<'a>) {
        let Some((Some("numRuns"), value)) = self.module.property(node) else {
            return;
        };
        let Some(count) = self.count(value) else {
            return;
        };
        if self.has_fixed_history(value) {
            return;
        }
        if is_single_run(count) {
            report.add(RULE, "singleRun", node, SINGLE_RUN);
        } else {
            let prefix = &self.settings.env_prefix;
            report.add(
                RULE,
                "literalRuns",
                node,
                format!("a literal run count does not scale with {prefix}_RUNS_MULTIPLIER: wrap it in `oracleRuns`, or pass it to `oraclePropertyOptions`"),
            );
        }
    }

    /// The number that `node` spells, or that a constant it names holds.
    fn count(&self, node: Node<'a>) -> Option<(f64, bool)> {
        number(node).or_else(|| number(self.module.constant(node)?))
    }

    /// Whether `count` is the `numRuns` of options that fix the history, or of a record
    /// that a matcher compares or a replay witness holds.
    fn has_fixed_history(&self, count: Node<'a>) -> bool {
        let property = self.module.parent(count);
        let Some((Some("numRuns"), _)) = self.module.property(property) else {
            return false;
        };
        let object = self.module.parent(property);
        matches!(object, AstKind::ObjectExpression(at) if self.fixes_history(at, object)
            || (self.settings.writes_witness(self.module.file) && is_serialized(self.module, at, object)))
    }

    fn fixes_history(&self, options: &'a ObjectExpression<'a>, object: Node<'a>) -> bool {
        let module = self.module;
        let fixed_seed = |seed: Node<'a>| self.count(seed).is_some();
        if module
            .option(options, "path")
            .is_some_and(|path| self.is_recorded_path(path))
            || module.option(options, "seed").is_some_and(fixed_seed)
        {
            return true;
        }
        let declares = |node: Node<'a>| {
            let call = module.constant(node).unwrap_or(node);
            fixed_seed_call(module, call)
                .and_then(|call| call.arguments.first())
                .is_some_and(|seed| fixed_seed(module.node(seed)))
        };
        let spreads = options.properties.iter().any(|property| {
            matches!(module.node(property), AstKind::SpreadElement(at)
                if declares(module.node(&at.argument)))
        });
        let parent = module.parent(object);
        let AstKind::CallExpression(call) = parent else {
            return spreads;
        };
        let position = call
            .arguments
            .iter()
            .position(|argument| argument.node_id() == object.node_id());
        let (root, members) = chain(module, module.node(&call.callee));
        spreads
            || (position == Some(1) && declares(parent))
            || (position.is_some()
                && (root == Some("expect")
                    || (root == Some("fc") && members.first() == Some(&"sample"))))
    }

    /// A `path` that a witness recorded: a literal, or a failure's path.
    fn is_recorded_path(&self, node: Node<'a>) -> bool {
        super::syntax::static_text(node).is_some()
            || self
                .module
                .member(node)
                .is_some_and(|member| member.dot() == Some("counterexamplePath"))
    }
}

fn is_single_run((count, unsigned): (f64, bool)) -> bool {
    unsigned && count <= 1.0
}

const SINGLE_RUN: &str = "one run without a fixed history checks one random history: pass a base run count to `oracleRuns` or `oraclePropertyOptions`, or give a recorded `path` or a constant `seed`";
const GUARDED: &str = "this test registers only under a condition, so it can stop running in ordinary runs: register it unconditionally, and select a replay with `oracleReplayRequested()`, `oracleReplaySkips(property)` or `oracleReplayTest(test, property)`";

fn disabled(name: &str) -> String {
    format!(
        "`.{name}` stops this test from enforcing its law: keep a known counterexample as a failing fixed history with `it.fails` and a fixed seed"
    )
}

fn alias(name: &str) -> String {
    format!(
        "`.{name}` is passed around as a value, which hides what it switches off: call it directly, or select a replay with `oracleReplayTest(test, property)`"
    )
}

fn alias_test(name: &str) -> String {
    format!(
        "`{name}` is passed around as a value, which hides what it registers: call it directly, or select a replay with `oracleReplayTest({name}, property)`"
    )
}
