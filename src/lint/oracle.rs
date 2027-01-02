//! What an oracle test does with its verdict, its seed and its own body.
use super::{Binding, SourceLint, ambient, contains_attr, disabled_cfg, unparen};
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::BTreeMap;
use syn::{
    Block, Expr, ExprCall, Item, ItemFn, Lit, Macro, Meta, Pat, Stmt, Token, parse::Parser,
    punctuated::Punctuated, spanned::Spanned, visit::Visit,
};

/// What the functions of a module return.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Helper {
    report: bool,
    verdict: bool,
    ambient: bool,
}

/// Functions that return `Ok` even if the implementation broke the law.
pub(super) fn returns_report(parts: &[&str]) -> bool {
    matches!(
        parts,
        ["tenkei", "conformance", "replay" | "check"]
            | [
                "tenkei",
                "campaign",
                "evaluate"
                    | "evaluate_async"
                    | "evaluate_with_async_model"
                    | "verify_determinism"
                    | "verify_determinism_async"
                    | "verify_determinism_with_async_model"
            ]
            | ["tenkei", "verification", "isolation", "audit"]
    )
}

/// Functions that return an error if the implementation broke the law.
fn returns_verdict(parts: &[&str]) -> bool {
    matches!(
        parts,
        ["tenkei", "compare"]
            | [
                "tenkei",
                "campaign",
                "run_campaign"
                    | "run_campaign_async"
                    | "run_campaign_with_async_model"
                    | "calibrate"
                    | "calibrate_async"
                    | "calibrate_with_async_model"
                    | "replay"
                    | "replay_async"
                    | "replay_with_async_model"
            ]
    )
}

/// Fields of a report that say nothing about violations.
fn statistic(field: &str) -> bool {
    matches!(
        field,
        "reach" | "law" | "histories" | "history_ids" | "states" | "transitions"
    )
}

/// How often tokens read only a statistic of each name, as in `report.histories`.
pub(super) fn count_statistics(tokens: TokenStream, names: &mut BTreeMap<String, usize>) {
    let tokens: Vec<_> = tokens.into_iter().collect();
    for (i, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(group) => count_statistics(group.stream(), names),
            TokenTree::Ident(name) => {
                if let [TokenTree::Punct(dot), TokenTree::Ident(field), ..] = &tokens[i + 1..]
                    && dot.as_char() == '.'
                    && statistic(&field.to_string())
                {
                    *names.entry(name.to_string()).or_default() += 1;
                }
            }
            _ => {}
        }
    }
}

/// Whether a pattern drops the value it matches.
pub(super) fn ignored(pattern: &Pat) -> bool {
    match pattern {
        Pat::Wild(_) | Pat::Rest(_) => true,
        Pat::Ident(name) => name.ident.to_string().starts_with('_'),
        Pat::Type(typed) => ignored(&typed.pat),
        Pat::TupleStruct(pat) => {
            pat.path
                .segments
                .last()
                .is_some_and(|s| s.ident == "Ok" || s.ident == "Some")
                && pat.elems.iter().all(ignored)
        }
        // Evaluation { reach, .. } leaves the violation unread.
        Pat::Struct(pat) => pat.fields.iter().all(|field| {
            matches!(&field.member, syn::Member::Named(name) if statistic(&name.to_string()))
                || ignored(&field.pat)
        }),
        _ => false,
    }
}

fn error_pattern(pattern: &Pat) -> bool {
    matches!(pattern, Pat::TupleStruct(pat)
        if pat.path.segments.last().is_some_and(|s| s.ident == "Err"))
}

/// Whether this expression fails the test.
fn panics(expr: &Expr) -> bool {
    match unparen(expr) {
        Expr::Macro(mac) => panicking(&mac.mac),
        Expr::Block(block) => block_panics(&block.block),
        _ => false,
    }
}

fn block_panics(block: &Block) -> bool {
    block.stmts.iter().any(|stmt| match stmt {
        Stmt::Macro(mac) => panicking(&mac.mac),
        Stmt::Expr(expr, _) => panics(expr),
        _ => false,
    })
}

fn panicking(mac: &Macro) -> bool {
    mac.path
        .segments
        .last()
        .is_some_and(|s| s.ident == "panic" || s.ident == "unreachable")
}

/// The value that a function returns at its end.
fn tail(block: &Block) -> Option<&Expr> {
    match block.stmts.last()? {
        Stmt::Expr(Expr::Return(ret), _) => ret.expr.as_deref(),
        Stmt::Expr(expr, None) => Some(expr),
        _ => None,
    }
}

fn literal(expr: &Expr) -> bool {
    match unparen(expr) {
        Expr::Lit(_) => true,
        Expr::Unary(value) => literal(&value.expr),
        Expr::Reference(value) => literal(&value.expr),
        _ => false,
    }
}

fn is_true(expr: &Expr) -> bool {
    matches!(unparen(expr), Expr::Lit(lit) if matches!(&lit.lit, Lit::Bool(b) if b.value))
}

fn macro_args(mac: &Macro) -> Option<Punctuated<Expr, Token![,]>> {
    Punctuated::parse_terminated.parse2(mac.tokens.clone()).ok()
}

/// Whether no line of the block can fail.
fn proves_nothing(block: &Block) -> bool {
    block.stmts.iter().all(idle)
}

fn idle(stmt: &Stmt) -> bool {
    match stmt {
        // Other items can be checks that the compiler makes.
        Stmt::Item(item) => matches!(item, Item::Use(_)),
        Stmt::Local(local) => local.init.as_ref().is_none_or(|init| literal(&init.expr)),
        Stmt::Macro(mac) => idle_macro(&mac.mac),
        Stmt::Expr(expr, _) => idle_expr(expr),
    }
}

fn idle_expr(expr: &Expr) -> bool {
    match unparen(expr) {
        Expr::Return(ret) => ret.expr.as_deref().is_none_or(idle_expr),
        Expr::Block(block) => proves_nothing(&block.block),
        Expr::Tuple(tuple) => tuple.elems.is_empty(),
        Expr::Macro(mac) => idle_macro(&mac.mac),
        Expr::Call(call) => {
            matches!(unparen(&call.func), Expr::Path(path) if path.path.is_ident("Ok"))
                && call.args.iter().all(idle_expr)
        }
        expr => literal(expr),
    }
}

fn idle_macro(mac: &Macro) -> bool {
    let Some(name) = mac.path.segments.last().map(|s| s.ident.to_string()) else {
        return false;
    };
    let Some(args) = macro_args(mac) else {
        return false;
    };
    match name.as_str() {
        "println" | "eprintln" | "print" | "eprint" => args.iter().all(literal),
        "assert" | "debug_assert" => args.first().is_some_and(is_true),
        "assert_eq" | "debug_assert_eq" | "assert_ne" | "debug_assert_ne" => {
            args.iter().take(2).all(literal)
        }
        _ => false,
    }
}

/// Whether a test returns before its first check.
fn returns_early(block: &Block) -> bool {
    let Some(at) = block
        .stmts
        .iter()
        .position(|stmt| !idle(stmt) || leaves(stmt))
    else {
        return false;
    };
    leaves(&block.stmts[at]) && !block.stmts[at + 1..].iter().all(idle)
}

fn leaves(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Expr(Expr::Return(_), _) => true,
        Stmt::Expr(Expr::If(e), _) => is_true(&e.cond) && e.then_branch.stmts.iter().any(leaves),
        _ => false,
    }
}

impl SourceLint<'_> {
    /// Learn which functions of a module return a report, a verdict or a random seed.
    pub(super) fn find_helpers(&mut self, items: &[Item]) {
        let functions: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                Item::Fn(f) => Some((f.sig.ident.to_string(), &f.block)),
                _ => None,
            })
            .collect();
        for (name, _) in &functions {
            self.helpers.remove(name);
        }
        // A helper can return the result of another one.
        loop {
            let mut changed = false;
            for (name, block) in &functions {
                let Some(value) = tail(block) else { continue };
                let mut helper = self.helpers.get(name).copied().unwrap_or_default();
                // Versions for other targets can share the name, so only add to it.
                helper.report |= self.report_value(value);
                helper.verdict |= self.verdict_value(value);
                helper.ambient |= self.ambient_seed(value);
                changed |= self
                    .helpers
                    .insert(name.clone(), helper)
                    .unwrap_or_default()
                    != helper;
            }
            if !changed {
                break;
            }
        }
    }

    fn helper(&self, call: &ExprCall) -> Helper {
        match unparen(&call.func) {
            Expr::Path(path) => path
                .path
                .segments
                .last()
                .filter(|_| {
                    let parts = &path.path.segments;
                    parts.len() == 1 || parts[0].ident == "super" || parts[0].ident == "self"
                })
                .and_then(|name| self.helpers.get(&name.ident.to_string()))
                .copied()
                .unwrap_or_default(),
            _ => Helper::default(),
        }
    }

    /// Whether this is a report, seen through the handling of execution errors.
    pub(super) fn report_value(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Call(call) => {
                let path = self.callee(call);
                returns_report(&path.iter().map(String::as_str).collect::<Vec<_>>())
                    || self.helper(call).report
            }
            Expr::Try(e) => self.report_value(&e.expr),
            Expr::Await(e) => self.report_value(&e.base),
            Expr::Reference(e) => self.report_value(&e.expr),
            Expr::MethodCall(call) => {
                matches!(
                    call.method.to_string().as_str(),
                    "unwrap" | "expect" | "map_err" | "context" | "with_context" | "ok" | "as_ref"
                ) && self.report_value(&call.receiver)
            }
            Expr::Path(path) => path
                .path
                .get_ident()
                .and_then(|name| self.binding(&name.to_string()))
                .is_some_and(|binding| binding.unread_report),
            _ => false,
        }
    }

    /// Whether this is a result whose error is the violation.
    fn verdict_value(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Call(call) => {
                let path = self.callee(call);
                returns_verdict(&path.iter().map(String::as_str).collect::<Vec<_>>())
                    || self.helper(call).verdict
            }
            Expr::Await(e) => self.verdict_value(&e.base),
            Expr::MethodCall(call) => {
                matches!(
                    call.method.to_string().as_str(),
                    "map" | "map_err" | "ok" | "err"
                ) && self.verdict_value(&call.receiver)
            }
            _ => false,
        }
    }

    /// Report an expression that leaves a report or a verdict unread.
    pub(super) fn dropped(&mut self, expr: &Expr) {
        let value = match unparen(expr) {
            Expr::Call(call)
                if call.args.len() == 1
                    && matches!(unparen(&call.func), Expr::Path(p)
                    if p.path.segments.last().is_some_and(|s| s.ident == "drop")) =>
            {
                &call.args[0]
            }
            // The compiler warns about an unused Result itself.
            Expr::Call(_) | Expr::Await(_) if !self.report_value(expr) => return,
            expr => expr,
        };
        if self.report_value(value) {
            self.unread_report(expr);
        } else if self.verdict_value(value) {
            self.unread_verdict(expr);
        }
    }

    /// Report `let _ = run_campaign(..)`.
    pub(super) fn ignored_verdict(&mut self, pattern: &Pat, value: &Expr) {
        if matches!(pattern, Pat::Wild(_) | Pat::Ident(_))
            && ignored(pattern)
            && self.verdict_value(value)
        {
            self.unread_verdict(pattern);
        }
    }

    pub(super) fn unread_report(&mut self, node: &impl Spanned) {
        self.findings.report(
            node.span(),
            "unread-report",
            "Ok only means that the histories ran. Assert passed(), or that there is no violation",
        );
    }

    fn unread_verdict(&mut self, node: &impl Spanned) {
        self.findings.report(
            node.span(),
            "unread-report",
            "The error is the broken law. Return it, or unwrap the result",
        );
    }

    /// Where an assertion tests only that the histories ran.
    fn success_only(&self, condition: &Expr) -> Option<proc_macro2::Span> {
        match unparen(condition) {
            Expr::MethodCall(call)
                if call.method == "is_ok" && self.report_value(&call.receiver) =>
            {
                Some(call.method.span())
            }
            Expr::Unary(not) if matches!(not.op, syn::UnOp::Not(_)) => match unparen(&not.expr) {
                Expr::MethodCall(call)
                    if call.method == "is_err" && self.report_value(&call.receiver) =>
                {
                    Some(call.method.span())
                }
                _ => None,
            },
            Expr::Macro(mac) if mac.mac.path.is_ident("matches") => {
                let parser = |input: syn::parse::ParseStream| {
                    let value: Expr = input.parse()?;
                    input.parse::<Token![,]>()?;
                    let pattern = Pat::parse_multi_with_leading_vert(input)?;
                    input.parse::<Option<Token![,]>>()?;
                    Ok((value, pattern))
                };
                let (value, pattern) = parser.parse2(mac.mac.tokens.clone()).ok()?;
                (self.report_value(&value) && ignored(&pattern)).then(|| mac.span())
            }
            Expr::Binary(e) if matches!(e.op, syn::BinOp::And(_)) => self
                .success_only(&e.left)
                .or_else(|| self.success_only(&e.right)),
            _ => None,
        }
    }

    /// Check the arguments of an assertion, which has no syntax tree.
    pub(super) fn assertion(&mut self, mac: &Macro) {
        let Some(name) = mac.path.segments.last().map(|s| s.ident.to_string()) else {
            return;
        };
        let name = name.trim_start_matches("debug_");
        if !matches!(name, "assert" | "assert_eq" | "assert_ne") {
            return;
        }
        let Some(args) = macro_args(mac) else { return };
        let condition = match name {
            "assert" => args.first(),
            "assert_eq" if args.get(1).is_some_and(is_true) => args.first(),
            "assert_eq" if args.first().is_some_and(is_true) => args.get(1),
            _ => None,
        };
        if let Some(span) = condition.and_then(|condition| self.success_only(condition)) {
            self.findings.report(
                span,
                "unread-report",
                "Ok only means that the histories ran. Assert passed(), or that there is no violation",
            );
        }
        struct Fields<'ast>(Vec<&'ast syn::ExprField>);
        impl<'ast> Visit<'ast> for Fields<'ast> {
            fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
                self.0.push(node);
                syn::visit::visit_expr_field(self, node);
            }
        }
        let mut fields = Fields(Vec::new());
        for arg in &args {
            fields.visit_expr(arg);
        }
        for field in fields.0 {
            self.statistic_only(field);
        }
    }

    /// Report `evaluate(..)?.reach`, which drops the rest of the report.
    pub(super) fn statistic_only(&mut self, node: &syn::ExprField) {
        // A local is checked where it is bound.
        if matches!(&node.member, syn::Member::Named(name) if statistic(&name.to_string()))
            && !matches!(unparen(&node.base), Expr::Path(_))
            && self.report_value(&node.base)
        {
            self.unread_report(&node.member);
        }
    }

    /// Report `if let Err(e) = replay(..) { panic!() }`, where a violation passes.
    pub(super) fn conditional_report(&mut self, node: &syn::ExprIf) {
        let Expr::Let(test) = unparen(&node.cond) else {
            return;
        };
        let succeeds = if error_pattern(&test.pat) {
            !node.else_branch.as_ref().is_some_and(|(_, e)| panics(e))
        } else {
            ignored(&test.pat) && !block_panics(&node.then_branch)
        };
        if succeeds && self.report_value(&test.expr) {
            self.unread_report(&test.pat);
        }
    }

    pub(super) fn matched_report(&mut self, node: &syn::ExprMatch) {
        let arm = node.arms.iter().find(|arm| !error_pattern(&arm.pat));
        if let Some(arm) = arm
            && node
                .arms
                .iter()
                .all(|arm| error_pattern(&arm.pat) || ignored(&arm.pat) && !panics(&arm.body))
            && self.report_value(&node.expr)
        {
            self.unread_report(&arm.pat);
        }
    }

    /// Whether the code after this binding reads only statistics of the report.
    pub(super) fn reads_statistics(&self, pattern: &Pat) -> bool {
        let pattern = match pattern {
            Pat::Type(typed) => &*typed.pat,
            pattern => pattern,
        };
        let Pat::Ident(name) = pattern else {
            return false;
        };
        let name = name.ident.to_string();
        let read = self.statistics.get(&name).copied().unwrap_or(0);
        self.mentions.get(&name) == Some(&(read + 1))
    }

    pub(super) fn ambient_seed(&self, expr: &Expr) -> bool {
        struct Seed<'a, 'src> {
            lint: &'a SourceLint<'src>,
            ambient: bool,
        }
        impl<'ast> Visit<'ast> for Seed<'_, '_> {
            fn visit_expr_call(&mut self, node: &'ast ExprCall) {
                let path = self.lint.callee(node);
                let parts: Vec<_> = path.iter().map(String::as_str).collect();
                self.ambient |= self.lint.helper(node).ambient || random_seed(&parts);
                syn::visit::visit_expr_call(self, node);
            }

            fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
                if let Some(name) = node.path.get_ident() {
                    self.ambient |= self
                        .lint
                        .binding(&name.to_string())
                        .is_some_and(|binding| binding.ambient_seed);
                }
            }

            fn visit_expr_closure(&mut self, _node: &'ast syn::ExprClosure) {}
        }

        let mut seed = Seed {
            lint: self,
            ambient: false,
        };
        seed.visit_expr(expr);
        seed.ambient
    }

    /// Give each name of `let (seed, n) = (random(), 3)` its own value.
    pub(super) fn bind_seeds(&mut self, pattern: &Pat, value: &Expr) {
        if let (Pat::Tuple(names), Expr::Tuple(values)) = (pattern, unparen(value))
            && names.elems.len() == values.elems.len()
        {
            for (name, value) in names.elems.iter().zip(&values.elems) {
                let ambient_seed = self.ambient_seed(value);
                self.bind(
                    name,
                    Binding {
                        ambient_seed,
                        ..Binding::default()
                    },
                );
            }
        }
    }

    /// Visit the function that `oracle_test!` registers as a test.
    pub(super) fn oracle_test(&mut self, attrs: &[syn::Attribute], mac: &Macro) {
        let tokens: Vec<_> = mac.tokens.clone().into_iter().collect();
        let start = tokens
            .iter()
            .position(|token| matches!(token, TokenTree::Ident(name) if name == "fn"));
        let Some(start) = start else { return };
        let Ok(function) = syn::parse2::<ItemFn>(tokens[start..].iter().cloned().collect()) else {
            return;
        };
        let inherited = self.disabled_module;
        self.disabled_module |= attrs.iter().any(|attr| disabled_cfg(&attr.meta));
        self.test_body(&function);
        self.disabled_module = inherited;
        self.visit_item_fn(&function);
    }

    pub(super) fn test_body(&mut self, test: &ItemFn) {
        let name = test.sig.ident.span();
        if self.disabled_module
            || returns_early(&test.block)
            || test
                .attrs
                .iter()
                .any(|attr| contains_attr(&attr.meta, "ignore") || disabled_cfg(&attr.meta))
        {
            self.findings
                .report(name, "no-disabled", "oracle test is disabled");
        } else if proves_nothing(&test.block) || self.only_compares_itself(&test.block) {
            self.findings
                .report(name, "no-unit-test", "empty oracle test enforces no law");
        }
    }

    /// Whether the only check compares a value with itself.
    fn only_compares_itself(&self, block: &Block) -> bool {
        struct Compare<'a, 'src> {
            lint: &'a SourceLint<'src>,
            same: bool,
        }
        impl<'ast> Visit<'ast> for Compare<'_, '_> {
            fn visit_expr_call(&mut self, node: &'ast ExprCall) {
                if self.lint.callee(node) == ["tenkei", "compare"]
                    && let [_, expected, actual] = node.args.iter().collect::<Vec<_>>()[..]
                {
                    let value = expected.to_token_stream().to_string();
                    self.same |=
                        !value.contains('(') && value == actual.to_token_stream().to_string();
                }
            }
        }
        let mut busy = block.stmts.iter().filter(|stmt| !idle(stmt));
        let (Some(Stmt::Expr(check, _)), None) = (busy.next(), busy.next()) else {
            return false;
        };
        let mut compare = Compare {
            lint: self,
            same: false,
        };
        compare.visit_expr(check);
        compare.same
    }
}

/// Attributes that register a function as a test.
pub(super) fn registers_test(meta: &Meta) -> bool {
    ["test", "rstest", "test_case", "wasm_bindgen_test"]
        .iter()
        .any(|name| contains_attr(meta, name))
}

/// Functions and macros that run a property without a Tenkei campaign.
pub(super) fn raw_property(path: &[String]) -> bool {
    let parts: Vec<_> = path.iter().map(String::as_str).collect();
    matches!(
        parts.as_slice(),
        ["proptest" | "quickcheck" | "prop_state_machine"]
            | ["proptest", "proptest" | "property_test"]
            | ["test_strategy", "proptest"]
            | ["quickcheck" | "quickcheck_macros", "quickcheck"]
            | ["proptest_state_machine", "prop_state_machine"]
            | ["bolero", "check"]
            | ["arbtest", "arbtest"]
    )
}

fn random_seed(parts: &[&str]) -> bool {
    if let [
        "std",
        "collections",
        "hash_map",
        "RandomState",
        "new" | "default",
    ]
    | ["std", "hash", "RandomState", "new" | "default"] = parts
    {
        return true;
    }
    ambient(parts)
        && matches!(
            parts,
            [
                "rand" | "chrono" | "time" | "getrandom" | "uuid" | "ulid" | "jiff" | "fastrand",
                ..
            ] | ["std", "time", ..]
                | ["std", "process", "id"]
                | ["tokio", "time", "Instant", "now"]
        )
}
