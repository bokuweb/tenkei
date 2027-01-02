use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
};

use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};
use quote::ToTokens;
use serde::Serialize;
use syn::{
    Attribute, BinOp, Block, Expr, ExprCall, ExprMethodCall, FnArg, Item, ItemFn, ItemMod, Macro,
    Meta, Pat, Path, Signature, Stmt, Token, Type, UseTree, parse::Parser, punctuated::Punctuated,
    spanned::Spanned, visit::Visit,
};

mod domain;
mod policy;

pub const USAGE: &str = "tenkei lint [--oracle <file>] [--model <file#function>] [--production <file>] [--domain <file|src-dir>] [--domain-design <file|src-dir>] [--domain-persistence <file|src-dir>] [--domain-deps <Cargo.toml>] [--domain-clippy <Cargo.toml>]";

#[derive(Serialize, Ord, PartialOrd, Eq, PartialEq)]
struct Diagnostic {
    file: String,
    line: usize,
    column: usize,
    rule: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Level::is_error")]
    level: Level,
}

#[derive(Clone, Copy, Serialize, Ord, PartialOrd, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Level {
    Error,
    Warning,
}

impl Level {
    fn is_error(&self) -> bool {
        *self == Self::Error
    }
}

struct Findings<'a> {
    file: &'a str,
    diagnostics: Vec<Diagnostic>,
}

impl Findings<'_> {
    fn report(&mut self, span: Span, rule: &'static str, message: impl Into<String>) {
        self.emit(Level::Error, span, rule, message.into());
    }

    fn emit(&mut self, level: Level, span: Span, rule: &'static str, message: String) {
        let start = span.start();
        self.diagnostics.push(Diagnostic {
            file: self.file.to_owned(),
            line: start.line,
            column: start.column + 1,
            rule,
            message,
            level,
        });
    }
}

enum Target<'a> {
    Domain(&'a str, domain::Checks),
    Dependencies(&'a str),
    Clippy(&'a str),
    Source(&'a str, SourceKind<'a>),
}

enum SourceKind<'a> {
    Oracle,
    Production,
    Model(&'a str),
}

fn targets(args: &[String]) -> Result<Vec<Target<'_>>, Box<dyn Error>> {
    let mut args = args.iter().map(String::as_str);
    let mut targets = Vec::new();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag {
            "--domain" if !value.is_empty() => {
                targets.push(Target::Domain(value, domain::Checks::Types))
            }
            "--domain-design" if !value.is_empty() => {
                targets.push(Target::Domain(value, domain::Checks::Design))
            }
            "--domain-persistence" if !value.is_empty() => {
                targets.push(Target::Domain(value, domain::Checks::Persistence))
            }
            "--domain-deps" if !value.is_empty() => targets.push(Target::Dependencies(value)),
            "--domain-clippy" if !value.is_empty() => targets.push(Target::Clippy(value)),
            "--oracle" if !value.is_empty() => {
                targets.push(Target::Source(value, SourceKind::Oracle))
            }
            "--production" if !value.is_empty() => {
                targets.push(Target::Source(value, SourceKind::Production))
            }
            "--model" => {
                let (file, function) = value
                    .rsplit_once('#')
                    .filter(|(file, function)| {
                        !file.is_empty() && function.split("::").all(|part| !part.is_empty())
                    })
                    .ok_or("expected --model <source.rs#function>")?;
                targets.push(Target::Source(file, SourceKind::Model(function)));
            }
            _ => return Err(format!("invalid lint option: {flag}").into()),
        }
    }
    if targets.is_empty() {
        return Err(format!("lint requires a target. Usage: {USAGE}").into());
    }
    Ok(targets)
}

pub fn run(args: &[String]) -> Result<i32, Box<dyn Error>> {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!(
            "{USAGE}\nSuppress a rule on the next line with // tenkei-ignore <rule> (# in Cargo.toml).\nSet deny, warn or off under [lint.rules] in tenkei.toml in the working directory.\nDeclare tables for --domain-persistence under [lint.state-tables.<name>] with writers and guards."
        );
        return Ok(0);
    }
    let mut policy = policy::Policy::load()?;
    let mut diagnostics = Vec::new();
    for target in targets(args)? {
        let (file, kind) = match target {
            Target::Domain(path, checks) => {
                diagnostics.extend(domain::sources(path, checks, &mut policy)?);
                continue;
            }
            Target::Dependencies(path) => {
                diagnostics.extend(domain::dependencies(path, &mut policy)?);
                continue;
            }
            Target::Clippy(path) => {
                if policy.enabled("domain-wildcard") {
                    diagnostics.extend(domain::clippy(path, &mut policy)?);
                }
                continue;
            }
            Target::Source(file, kind) => (file, kind),
        };
        let source = fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
        let syntax = syn::parse_file(&source).map_err(|error| format!("{file}: {error}"))?;
        let findings = Findings {
            file,
            diagnostics: Vec::new(),
        };
        let result = match kind {
            SourceKind::Oracle | SourceKind::Production => {
                let mut lint = SourceLint {
                    findings,
                    production: matches!(kind, SourceKind::Production),
                    disabled_module: false,
                    development_only: false,
                    imports: Vec::new(),
                    bindings: Vec::new(),
                    macros: Vec::new(),
                    mentions: BTreeMap::new(),
                };
                lint.visit_file(&syntax);
                lint.findings
            }
            SourceKind::Model(function) => {
                let (items, entry) = locate_model(&syntax.items, function).ok_or_else(|| {
                    format!("{file}: expected exactly one inline function named {function}")
                })?;
                let imports = item_imports(items);
                let functions = items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
                        _ => None,
                    })
                    .collect();
                let mut lint = EffectLint {
                    findings,
                    imports: vec![imports],
                    own_elapsed: defines_elapsed(&syntax),
                    scope: EffectScope::Model {
                        functions,
                        visited: BTreeSet::new(),
                    },
                    bindings: Vec::new(),
                };
                lint.visit_function(entry);
                lint.findings
            }
        };
        policy.scan(
            file,
            &source,
            match kind {
                SourceKind::Oracle => policy::ORACLE,
                SourceKind::Production => policy::PRODUCTION,
                SourceKind::Model(_) => policy::MODEL,
            },
        );
        diagnostics.extend(result.diagnostics);
    }
    policy.apply(&mut diagnostics);
    diagnostics.sort_unstable();
    diagnostics.dedup();
    println!("{}", serde_json::to_string_pretty(&diagnostics)?);
    Ok(i32::from(diagnostics.iter().any(|d| d.level.is_error())))
}

#[derive(Clone, Copy, Default)]
struct Binding {
    probe: bool,
    ambient_seed: bool,
    /// A Tenkei report that no other code in this function mentions.
    unread_report: bool,
}

struct SourceLint<'a> {
    findings: Findings<'a>,
    production: bool,
    disabled_module: bool,
    development_only: bool,
    imports: Vec<Imports>,
    bindings: Vec<BTreeMap<String, Binding>>,
    macros: Vec<BTreeSet<String>>,
    /// How often the current function mentions each name.
    mentions: BTreeMap<String, usize>,
}

/// Functions that return `Ok` even if the implementation broke the law.
fn returns_report(parts: &[&str]) -> bool {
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

fn count_names(tokens: TokenStream, names: &mut BTreeMap<String, usize>) {
    for token in tokens {
        match token {
            TokenTree::Group(group) => count_names(group.stream(), names),
            TokenTree::Ident(name) => *names.entry(name.to_string()).or_default() += 1,
            // A format string can name its values.
            TokenTree::Literal(text) => {
                let text = text.to_string();
                for name in text.split('{').skip(1) {
                    let end = name.find(|c: char| !c.is_alphanumeric() && c != '_');
                    *names
                        .entry(name[..end.unwrap_or(name.len())].to_owned())
                        .or_default() += 1;
                }
            }
            TokenTree::Punct(_) => {}
        }
    }
}

/// Whether a pattern drops the value it matches.
fn ignored(pattern: &Pat) -> bool {
    match pattern {
        Pat::Wild(_) => true,
        Pat::Ident(name) => name.ident.to_string().starts_with('_'),
        Pat::Type(typed) => ignored(&typed.pat),
        _ => false,
    }
}

impl SourceLint<'_> {
    /// Whether this is a report, seen through the handling of execution errors.
    fn report_value(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Call(call) => {
                let path = self.callee(call);
                returns_report(&path.iter().map(String::as_str).collect::<Vec<_>>())
            }
            Expr::Try(e) => self.report_value(&e.expr),
            Expr::Await(e) => self.report_value(&e.base),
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

    /// Whether this expression leaves a report without reading its verdict.
    fn drops_report(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Call(call)
                if matches!(unparen(&call.func), Expr::Path(p)
                    if p.path.segments.last().is_some_and(|s| s.ident == "drop")) =>
            {
                call.args.first().is_some_and(|arg| self.report_value(arg))
            }
            expr => self.report_value(expr),
        }
    }

    /// Where an assertion tests only that the histories ran.
    fn success_only(&self, condition: &Expr) -> Option<Span> {
        match unparen(condition) {
            Expr::MethodCall(call)
                if call.method == "is_ok" && self.report_value(&call.receiver) =>
            {
                Some(call.method.span())
            }
            Expr::Binary(e) if matches!(e.op, BinOp::And(_)) => self
                .success_only(&e.left)
                .or_else(|| self.success_only(&e.right)),
            _ => None,
        }
    }

    fn unread_report(&mut self, span: Span) {
        self.findings.report(
            span,
            "unread-report",
            "Ok only means that the histories ran. Assert passed(), or that there is no violation",
        );
    }

    fn resolve(&self, path: &Path) -> Vec<String> {
        if path.leading_colon.is_none()
            && let Some(name) = path.get_ident()
            && self.binding(&name.to_string()).is_some()
        {
            return Vec::new();
        }
        resolve(path, &self.imports)
    }

    fn binding(&self, name: &str) -> Option<Binding> {
        self.bindings
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn in_module(&mut self, items: &[Item]) {
        let previous_imports = std::mem::replace(&mut self.imports, vec![item_imports(items)]);
        let previous_bindings = std::mem::take(&mut self.bindings);
        self.macros.push(BTreeSet::new());
        for item in items {
            self.visit_item(item);
        }
        self.macros.pop();
        self.bindings = previous_bindings;
        self.imports = previous_imports;
    }

    fn guarded(&mut self, attributes: &[Attribute], visit: impl FnOnce(&mut Self)) {
        let guarded = self.development_only;
        self.development_only |= attributes.iter().any(development_only);
        visit(self);
        self.development_only = guarded;
    }

    fn function<'ast>(&mut self, sig: &'ast Signature, body: &'ast Block) {
        let previous = std::mem::replace(&mut self.bindings, vec![BTreeMap::new()]);
        let mentions = std::mem::take(&mut self.mentions);
        if !self.production {
            count_names(body.to_token_stream(), &mut self.mentions);
        }
        for input in &sig.inputs {
            if let FnArg::Typed(input) = input {
                self.bind(
                    &input.pat,
                    Binding {
                        probe: self.probe_type(&input.ty),
                        ..Binding::default()
                    },
                );
            }
        }
        self.visit_block(body);
        self.bindings = previous;
        self.mentions = mentions;
    }

    fn conditional_block(&mut self, condition: &Expr, body: &Block) {
        self.bindings.push(BTreeMap::new());
        self.visit_condition(condition);
        self.visit_block(body);
        self.bindings.pop();
    }

    fn visit_condition(&mut self, condition: &Expr) {
        match unparen(condition) {
            Expr::Let(expression) => {
                syn::visit::visit_expr_let(self, expression);
                self.bind(&expression.pat, Binding::default());
            }
            Expr::Binary(expression) if matches!(expression.op, BinOp::And(_)) => {
                self.visit_condition(&expression.left);
                self.visit_condition(&expression.right);
            }
            _ => self.visit_expr(condition),
        }
    }

    fn bind(&mut self, pattern: &Pat, binding: Binding) {
        let names = pattern_names(pattern);
        if let Some(scope) = self.bindings.last_mut() {
            let entry = if names.len() == 1 {
                binding
            } else {
                Binding::default()
            };
            scope.extend(names.into_iter().map(|name| (name, entry)));
        }
    }

    fn probe_type(&self, ty: &Type) -> bool {
        match ty {
            Type::Reference(reference) => self.probe_type(&reference.elem),
            Type::Paren(paren) => self.probe_type(&paren.elem),
            Type::Path(value) if value.qself.is_none() => {
                self.resolve(&value.path) == ["tenkei", "probe", "Probes"]
            }
            _ => false,
        }
    }

    fn probe_receiver(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Path(path) => path
                .path
                .get_ident()
                .and_then(|ident| self.binding(&ident.to_string()))
                .is_some_and(|binding| binding.probe),
            Expr::Reference(reference) => self.probe_receiver(&reference.expr),
            Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
                self.probe_receiver(&unary.expr)
            }
            Expr::Call(call) => self.callee(call) == ["tenkei", "probe", "Probes", "new"],
            _ => false,
        }
    }

    fn callee(&self, call: &ExprCall) -> Vec<String> {
        match unparen(&call.func) {
            Expr::Path(callee) if callee.qself.is_none() => self.resolve(&callee.path),
            _ => Vec::new(),
        }
    }

    fn ambient_seed(&self, expr: &Expr) -> bool {
        struct Seed<'a, 'src> {
            lint: &'a SourceLint<'src>,
            ambient: bool,
        }
        impl<'ast> Visit<'ast> for Seed<'_, '_> {
            fn visit_expr_call(&mut self, node: &'ast ExprCall) {
                let path = self.lint.callee(node);
                let parts: Vec<_> = path.iter().map(String::as_str).collect();
                if matches!(
                    parts.first(),
                    Some(
                        &("rand"
                            | "chrono"
                            | "time"
                            | "getrandom"
                            | "uuid"
                            | "ulid"
                            | "jiff"
                            | "fastrand")
                    )
                ) && ambient(&parts)
                    || matches!(
                        parts.as_slice(),
                        ["std", "time", "SystemTime" | "Instant", "now"]
                            | ["tokio", "time", "Instant", "now"]
                    )
                {
                    self.ambient = true;
                }
                syn::visit::visit_expr_call(self, node);
            }

            fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
                if let Some(name) = node.path.get_ident()
                    && self
                        .lint
                        .binding(&name.to_string())
                        .is_some_and(|binding| binding.ambient_seed)
                {
                    self.ambient = true;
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

    fn probe_call<'ast>(
        &self,
        expr: &'ast Expr,
    ) -> Option<(&'ast [Attribute], &'ast Expr, &'ast Expr)> {
        match unparen(expr) {
            Expr::Call(call)
                if self.callee(call) == ["tenkei", "probe", "Probes", "record"]
                    && call.args.len() == 3 =>
            {
                Some((&call.attrs, &call.args[1], &call.args[2]))
            }
            Expr::MethodCall(call) if self.probe_method(call) && call.args.len() == 2 => {
                Some((&call.attrs, &call.args[0], &call.args[1]))
            }
            _ => None,
        }
    }

    fn probe_method(&self, call: &ExprMethodCall) -> bool {
        call.method == "record" && self.probe_receiver(&call.receiver)
    }

    fn invalid_probe(&mut self, span: Span) {
        self.findings.report(span, "probe-form",
            "use a standalone, compile-time development-only probe with a literal package#name and a side-effect-free condition");
    }
}

impl<'ast> Visit<'ast> for SourceLint<'_> {
    fn visit_file(&mut self, file: &'ast syn::File) {
        self.disabled_module = file.attrs.iter().any(|attr| disabled_cfg(&attr.meta));
        self.guarded(&file.attrs, |lint| {
            lint.in_module(&file.items);
            for attr in &file.attrs {
                lint.visit_attribute(attr);
            }
        });
    }

    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        let inherited = self.disabled_module;
        self.disabled_module |= node.attrs.iter().any(|attr| disabled_cfg(&attr.meta));
        for attr in &node.attrs {
            self.visit_attribute(attr);
        }
        if let Some((_, items)) = &node.content {
            self.guarded(&node.attrs, |lint| lint.in_module(items));
        }
        self.disabled_module = inherited;
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if !self.production
            && node
                .attrs
                .iter()
                .any(|attr| contains_attr(&attr.meta, "test"))
        {
            if self.disabled_module
                || node
                    .attrs
                    .iter()
                    .any(|attr| contains_attr(&attr.meta, "ignore") || disabled_cfg(&attr.meta))
            {
                self.findings.report(
                    node.sig.ident.span(),
                    "no-disabled",
                    "oracle test is disabled",
                );
            } else if node.block.stmts.is_empty() {
                self.findings.report(
                    node.sig.ident.span(),
                    "no-unit-test",
                    "empty oracle test enforces no law",
                );
            }
        }
        for attr in &node.attrs {
            self.visit_attribute(attr);
        }
        self.guarded(&node.attrs, |lint| lint.function(&node.sig, &node.block));
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        for attr in &node.attrs {
            self.visit_attribute(attr);
        }
        self.guarded(&node.attrs, |lint| lint.function(&node.sig, &node.block));
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        self.guarded(&node.attrs, |lint| syn::visit::visit_item_impl(lint, node));
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.imports
            .push(item_imports(block.stmts.iter().filter_map(
                |stmt| match stmt {
                    Stmt::Item(item) => Some(item),
                    _ => None,
                },
            )));
        self.bindings.push(BTreeMap::new());
        self.macros.push(BTreeSet::new());
        syn::visit::visit_block(self, block);
        self.macros.pop();
        self.bindings.pop();
        self.imports.pop();
    }

    fn visit_expr_block(&mut self, node: &'ast syn::ExprBlock) {
        self.guarded(&node.attrs, |lint| syn::visit::visit_expr_block(lint, node));
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.guarded(&node.attrs, |lint| {
            lint.conditional_block(&node.cond, &node.then_branch);
            if let Some((_, otherwise)) = &node.else_branch {
                lint.visit_expr(otherwise);
            }
        });
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.guarded(&node.attrs, |lint| {
            lint.conditional_block(&node.cond, &node.body);
        });
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.bindings.push(BTreeMap::new());
        self.bind(&node.pat, Binding::default());
        self.guarded(&node.attrs, |lint| syn::visit::visit_arm(lint, node));
        self.bindings.pop();
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.guarded(&node.attrs, |lint| {
            lint.visit_expr(&node.expr);
            lint.bindings.push(BTreeMap::new());
            lint.bind(&node.pat, Binding::default());
            lint.visit_block(&node.body);
            lint.bindings.pop();
        });
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.bindings.push(BTreeMap::new());
        for input in &node.inputs {
            self.bind(input, Binding::default());
        }
        syn::visit::visit_expr_closure(self, node);
        self.bindings.pop();
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        syn::visit::visit_local(self, local);
        let probe = match &local.pat {
            Pat::Type(pattern) => self.probe_type(&pattern.ty),
            _ => local
                .init
                .as_ref()
                .is_some_and(|init| self.probe_receiver(&init.expr)),
        };
        let ambient_seed = matches!(&local.pat, Pat::Ident(name) if name.mutability.is_none())
            && !self.production
            && local
                .init
                .as_ref()
                .is_some_and(|init| self.ambient_seed(&init.expr));
        let report = !self.production
            && local
                .init
                .as_ref()
                .is_some_and(|init| self.report_value(&init.expr));
        if report && ignored(&local.pat) {
            self.unread_report(local.pat.span());
        }
        // The second mention is the one that is being checked.
        let unread_report = report
            && matches!(&local.pat, Pat::Ident(name)
                if self.mentions.get(&name.ident.to_string()) == Some(&2));
        self.bind(
            &local.pat,
            Binding {
                probe,
                ambient_seed,
                unread_report,
            },
        );
    }

    fn visit_stmt(&mut self, node: &'ast Stmt) {
        if !self.production
            && let Stmt::Expr(expr, Some(_)) = node
            && self.drops_report(expr)
        {
            self.unread_report(expr.span());
        }
        if self.production
            && let Stmt::Expr(expr, Some(_)) = node
            && let Some((attributes, name, condition)) = self.probe_call(expr)
            && (self.development_only || attributes.iter().any(development_only))
            && valid_probe_name(name)
            && safe_condition(condition)
        {
            match unparen(expr) {
                Expr::Call(call) => self.visit_expr(&call.args[0]),
                Expr::MethodCall(call) => self.visit_expr(&call.receiver),
                _ => unreachable!("probe_call matched a call"),
            }
            self.visit_expr(condition);
            return;
        }
        syn::visit::visit_stmt(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if self.production
            && node.qself.is_none()
            && self.resolve(&node.path) == ["tenkei", "probe", "Probes", "record"]
        {
            self.invalid_probe(node.span());
        }
        syn::visit::visit_expr_path(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        if !self.production && node.method == "is_ok" && self.report_value(&node.receiver) {
            self.unread_report(node.method.span());
        }
        if self.production && self.probe_method(node) {
            self.invalid_probe(node.method.span());
        }
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        if !self.production
            && node.qself.is_none()
            && self.resolve(&node.path) == ["tenkei", "registry", "HistoryRoute", "FixedSeed"]
            && let Some(seed) = node
                .fields
                .iter()
                .find(|field| matches!(&field.member, syn::Member::Named(name) if name == "seed"))
            && self.ambient_seed(&seed.expr)
        {
            self.findings.report(
                seed.span(),
                "replayable-seed",
                "use a fixed or recorded seed, or declare the campaign as UnpinnedRandom",
            );
        }
        syn::visit::visit_expr_struct(self, node);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        let name = resolve(&node.path, &self.imports);
        let shadowed = node.path.get_ident().is_some_and(|name| {
            self.macros
                .iter()
                .rev()
                .any(|scope| scope.contains(&name.to_string()))
        });
        if !self.production && !shadowed && raw_property_registration(&name) {
            self.findings.report(
                node.path.span(),
                "oracle-property-only",
                "register the history with a Tenkei campaign instead of a raw property macro",
            );
        }
        if !self.production
            && node
                .path
                .segments
                .last()
                .is_some_and(|s| s.ident == "assert" || s.ident == "debug_assert")
            && let Ok(args) =
                Punctuated::<Expr, Token![,]>::parse_terminated.parse2(node.tokens.clone())
            && let Some(condition) = args.first()
            && let Some(span) = self.success_only(condition)
        {
            self.unread_report(span);
        }
        syn::visit::visit_macro(self, node);
    }

    fn visit_item_macro(&mut self, node: &'ast syn::ItemMacro) {
        syn::visit::visit_item_macro(self, node);
        if node.mac.path.is_ident("macro_rules")
            && let Some(name) = &node.ident
            && let Some(scope) = self.macros.last_mut()
        {
            scope.insert(name.to_string());
        }
    }

    fn visit_attribute(&mut self, node: &'ast Attribute) {
        let name = self.resolve(node.path());
        if !self.production
            && (name == ["quickcheck"] || name == ["quickcheck_macros", "quickcheck"])
        {
            self.findings.report(
                node.path().span(),
                "oracle-property-only",
                "register the history with a Tenkei campaign instead of #[quickcheck]",
            );
        }
        if attempts_to_disable(&node.meta) {
            self.findings.report(
                node.path().span(),
                "no-oracle-disable",
                "Rust attributes cannot disable Tenkei rules. Use // tenkei-ignore <rule> on the preceding line",
            );
        }
        syn::visit::visit_attribute(self, node);
    }
}

fn raw_property_registration(path: &[String]) -> bool {
    match path {
        [name] => matches!(
            name.as_str(),
            "proptest" | "quickcheck" | "prop_state_machine"
        ),
        [package, name] => matches!(
            (package.as_str(), name.as_str()),
            ("proptest", "proptest")
                | ("quickcheck", "quickcheck")
                | ("proptest_state_machine", "prop_state_machine")
        ),
        _ => false,
    }
}

fn contains_attr(meta: &Meta, name: &str) -> bool {
    if meta
        .path()
        .segments
        .last()
        .is_some_and(|last| last.ident == name)
    {
        return true;
    }
    enabled_cfg_attr(meta, |meta| contains_attr(meta, name))
}

fn enabled_cfg_attr(meta: &Meta, matches: impl Fn(&Meta) -> bool) -> bool {
    if let Meta::List(list) = meta
        && list.path.is_ident("cfg_attr")
        && let Some(items) = args(list)
        && let Some(condition) = items.first()
        && cfg_value(condition, CfgContext::Test) == Some(true)
    {
        return items.iter().skip(1).any(matches);
    }
    false
}

fn attempts_to_disable(meta: &Meta) -> bool {
    let Meta::List(list) = meta else { return false };
    let Some(items) = args(list) else {
        return false;
    };
    if list.path.is_ident("cfg_attr") {
        return items.iter().skip(1).any(attempts_to_disable);
    }
    list.path.is_ident("allow")
        && items.iter().any(|item| {
            let mut segments = item.path().segments.iter();
            segments
                .next()
                .is_some_and(|tool| tool.ident == "tenkei" || tool.ident == "oracle")
                && segments.next().is_some()
        })
}

fn development_only(attr: &Attribute) -> bool {
    let Meta::List(list) = &attr.meta else {
        return false;
    };
    if !list.path.is_ident("cfg") {
        return false;
    }
    args(list).is_some_and(|items| {
        items.len() == 1 && cfg_value(&items[0], CfgContext::Production) == Some(false)
    })
}

fn development_expr(expr: &Expr) -> bool {
    let attrs = match expr {
        // syn attaches statement attributes to the left operand of assignments.
        Expr::Assign(e) => return development_expr(&e.left),
        Expr::Binary(e) => return development_expr(&e.left),
        Expr::Field(e) => &e.attrs,
        Expr::Index(e) => &e.attrs,
        Expr::Unary(e) => &e.attrs,
        Expr::Path(e) => &e.attrs,
        Expr::Paren(e) => &e.attrs,
        Expr::MethodCall(e) => &e.attrs,
        Expr::Block(e) => &e.attrs,
        Expr::Call(e) => &e.attrs,
        Expr::If(e) => &e.attrs,
        Expr::Match(e) => &e.attrs,
        Expr::Return(e) => &e.attrs,
        Expr::Try(e) => &e.attrs,
        _ => return false,
    };
    attrs.iter().any(development_only)
}

fn unparen(expr: &Expr) -> &Expr {
    match expr {
        Expr::Paren(paren) => unparen(&paren.expr),
        Expr::Group(group) => unparen(&group.expr),
        _ => expr,
    }
}

fn valid_probe_name(expr: &Expr) -> bool {
    let Expr::Lit(literal) = unparen(expr) else {
        return false;
    };
    let syn::Lit::Str(name) = &literal.lit else {
        return false;
    };
    let name = name.value();
    let Some((package, site)) = name.split_once('#') else {
        return false;
    };
    let mut package = package.bytes();
    let mut site = site.bytes();
    package.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && package.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && site.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && site.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

fn compound_assignment(op: &BinOp) -> bool {
    matches!(
        op,
        BinOp::AddAssign(_)
            | BinOp::SubAssign(_)
            | BinOp::MulAssign(_)
            | BinOp::DivAssign(_)
            | BinOp::RemAssign(_)
            | BinOp::BitXorAssign(_)
            | BinOp::BitAndAssign(_)
            | BinOp::BitOrAssign(_)
            | BinOp::ShlAssign(_)
            | BinOp::ShrAssign(_)
    )
}

fn safe_condition(condition: &Expr) -> bool {
    struct Condition {
        safe: bool,
    }
    impl<'ast> Visit<'ast> for Condition {
        fn visit_expr(&mut self, node: &'ast Expr) {
            let forbidden = match node {
                Expr::Assign(_)
                | Expr::Await(_)
                | Expr::Yield(_)
                | Expr::Return(_)
                | Expr::Break(_)
                | Expr::Continue(_)
                | Expr::Unsafe(_)
                | Expr::Macro(_) => true,
                Expr::Reference(expr) => expr.mutability.is_some(),
                Expr::Closure(expr) => matches!(&*expr.body, Expr::Block(_)),
                Expr::Binary(expr) => compound_assignment(&expr.op),
                _ => false,
            };
            if forbidden {
                self.safe = false;
            } else {
                syn::visit::visit_expr(self, node);
            }
        }
    }
    let mut check = Condition { safe: true };
    check.visit_expr(condition);
    check.safe
}

fn args(meta: &syn::MetaList) -> Option<Punctuated<Meta, Token![,]>> {
    Punctuated::<Meta, Token![,]>::parse_terminated
        .parse2(meta.tokens.clone())
        .ok()
}

fn disabled_cfg(meta: &Meta) -> bool {
    let Meta::List(list) = meta else { return false };
    if list.path.is_ident("cfg_attr") {
        return enabled_cfg_attr(meta, disabled_cfg);
    }
    if !list.path.is_ident("cfg") {
        return false;
    }
    args(list).and_then(|items| {
        if items.len() == 1 {
            cfg_value(&items[0], CfgContext::Test)
        } else {
            None
        }
    }) == Some(false)
}

#[derive(Clone, Copy)]
enum CfgContext {
    Test,
    Production,
}

fn cfg_value(meta: &Meta, context: CfgContext) -> Option<bool> {
    if meta.path().is_ident("test") {
        return Some(matches!(context, CfgContext::Test));
    }
    if meta.path().is_ident("debug_assertions") && matches!(context, CfgContext::Production) {
        return Some(false);
    }
    let Meta::List(list) = meta else { return None };
    let items = args(list)?;
    let name = list.path.get_ident()?.to_string();
    if name == "not" {
        return (items.len() == 1)
            .then(|| cfg_value(&items[0], context).map(|value| !value))
            .flatten();
    }
    let decisive = match name.as_str() {
        "any" => true,
        "all" => false,
        _ => return None,
    };
    let mut unknown = false;
    for item in items {
        match cfg_value(&item, context) {
            Some(value) if value == decisive => return Some(decisive),
            Some(_) => {}
            None => unknown = true,
        }
    }
    (!unknown).then_some(!decisive)
}

fn locate_model<'a>(items: &'a [Item], selector: &str) -> Option<(&'a [Item], &'a ItemFn)> {
    let mut items = items;
    let mut parts = selector.split("::").peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            let mut candidates = items.iter().filter_map(|item| match item {
                Item::Mod(module) if module.ident == part => {
                    module.content.as_ref().map(|(_, items)| items)
                }
                _ => None,
            });
            items = candidates.next()?;
            if candidates.next().is_some() {
                return None;
            }
        } else {
            let mut candidates = items.iter().filter_map(|item| match item {
                Item::Fn(function) if function.sig.ident == part => Some(function),
                _ => None,
            });
            let function = candidates.next()?;
            return candidates.next().is_none().then_some((items, function));
        }
    }
    None
}

type Imports = BTreeMap<String, Vec<String>>;

fn add_import(tree: &UseTree, prefix: &mut Vec<String>, aliases: &mut Imports) {
    match tree {
        UseTree::Path(part) => {
            prefix.push(part.ident.to_string());
            add_import(&part.tree, prefix, aliases);
            prefix.pop();
        }
        UseTree::Name(part) if part.ident == "self" => {
            if let Some(name) = prefix.last() {
                aliases.insert(name.to_owned(), prefix.clone());
            }
        }
        UseTree::Name(part) => {
            let name = part.ident.to_string();
            let mut path = prefix.clone();
            path.push(name.clone());
            aliases.insert(name, path);
        }
        UseTree::Rename(part) => {
            let mut path = prefix.clone();
            if part.ident != "self" {
                path.push(part.ident.to_string());
            }
            aliases.insert(part.rename.to_string(), path);
        }
        UseTree::Group(group) => {
            for tree in &group.items {
                add_import(tree, prefix, aliases);
            }
        }
        // A star cannot start a name, so this entry never hides one.
        UseTree::Glob(_) => {
            aliases.insert(format!("*{}", prefix.join("::")), prefix.clone());
        }
    }
}

fn item_imports<'a>(items: impl IntoIterator<Item = &'a Item>) -> Imports {
    let mut imports = Imports::new();
    for item in items {
        let local = match item {
            Item::Use(item) => {
                add_import(&item.tree, &mut Vec::new(), &mut imports);
                continue;
            }
            Item::Struct(item) => &item.ident,
            Item::Enum(item) => &item.ident,
            Item::Mod(item) => &item.ident,
            Item::Type(item) => &item.ident,
            _ => continue,
        };
        imports.insert(local.to_string(), vec!["<local>".into(), local.to_string()]);
    }
    imports
}

enum EffectScope<'ast> {
    Model {
        functions: BTreeMap<String, &'ast ItemFn>,
        visited: BTreeSet<String>,
    },
    Domain,
}

struct EffectLint<'a, 'ast> {
    findings: Findings<'a>,
    imports: Vec<Imports>,
    /// Whether the scanned code has its own `elapsed` function.
    own_elapsed: bool,
    scope: EffectScope<'ast>,
    bindings: Vec<BTreeSet<String>>,
}

impl<'ast> EffectLint<'_, 'ast> {
    fn visit_function(&mut self, function: &'ast ItemFn) {
        if let EffectScope::Model { visited, .. } = &mut self.scope
            && !visited.insert(function.sig.ident.to_string())
        {
            return;
        }
        let local_imports = self.imports.split_off(1);
        self.visit_body(&function.sig, &function.block);
        self.imports.extend(local_imports);
    }

    fn visit_body(&mut self, signature: &Signature, body: &'ast Block) {
        let parameters = signature
            .inputs
            .iter()
            .filter_map(|input| match input {
                FnArg::Typed(typed) => Some(pattern_names(&typed.pat)),
                _ => None,
            })
            .flatten()
            .collect();
        let caller_bindings = std::mem::replace(&mut self.bindings, vec![parameters]);
        self.visit_block(body);
        self.bindings = caller_bindings;
    }

    fn reference(&mut self, callee: &Path) {
        if callee.get_ident().is_some_and(|name| {
            self.bindings
                .iter()
                .any(|scope| scope.contains(&name.to_string()))
        }) {
            return;
        }
        let path = resolve(callee, &self.imports);
        let parts: Vec<_> = path.iter().map(String::as_str).collect();
        match &self.scope {
            EffectScope::Domain if ambient(&parts) || domain_io(&parts) => {
                self.findings.report(
                    callee.span(),
                    "domain-impure",
                    format!(
                        "Move {} outside the domain and pass in its result",
                        path.join("::")
                    ),
                );
            }
            EffectScope::Model { .. } if ambient(&parts) => {
                self.findings.report(
                    callee.span(),
                    "pure-model",
                    format!(
                        "move {} into the driver and pass its result as an observation",
                        path.join("::")
                    ),
                );
            }
            EffectScope::Model { functions, .. } => {
                if let [function] | ["self", function] = parts.as_slice()
                    && let Some(function) = functions.get(*function)
                {
                    self.visit_function(function);
                }
            }
            EffectScope::Domain => {}
        }
    }

    /// Macro input has no syntax tree. Read qualified paths and direct calls from it.
    fn tokens(&mut self, tokens: TokenStream) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let colon =
            |i: usize| matches!(tokens.get(i), Some(TokenTree::Punct(p)) if p.as_char() == ':');
        let mut i = 0;
        while i < tokens.len() {
            let start = i;
            i += 1;
            match &tokens[start] {
                TokenTree::Group(group) => self.tokens(group.stream()),
                TokenTree::Ident(_) => {
                    while colon(i)
                        && colon(i + 1)
                        && matches!(tokens.get(i + 2), Some(TokenTree::Ident(_)))
                    {
                        i += 3;
                    }
                    let called = matches!(tokens.get(i), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis);
                    let member = start > 0
                        && matches!(&tokens[start - 1], TokenTree::Punct(p) if p.as_char() == '.');
                    if !member
                        && (called || i > start + 1)
                        && let Ok(path) =
                            syn::parse2::<Path>(tokens[start..i].iter().cloned().collect())
                    {
                        self.reference(&path);
                    }
                }
                _ => {}
            }
        }
    }
}

fn resolve(path: &Path, imports: &[Imports]) -> Vec<String> {
    let mut segments: Vec<_> = path
        .segments
        .iter()
        .map(|part| part.ident.to_string())
        .collect();
    if path.leading_colon.is_some() {
        return segments;
    }
    // An explicit name takes precedence over a glob import.
    if let Some(first) = segments.first()
        && !imports.iter().any(|scope| scope.contains_key(first))
    {
        let known = imports
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().filter(|(name, _)| name.starts_with('*')))
            .map(|(_, prefix)| [prefix.as_slice(), &segments].concat())
            .find(|path| {
                let parts: Vec<_> = path.iter().map(String::as_str).collect();
                // A bare function name is more likely to be a local one.
                (segments.len() > 1 || first == "thread_rng")
                    && (ambient(&parts) || domain_io(&parts))
                    || returns_report(&parts)
            });
        if let Some(path) = known {
            return path;
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(first) = segments.first() {
        let Some(target) = imports.iter().rev().find_map(|scope| scope.get(first)) else {
            break;
        };
        if target.first() == Some(first) {
            segments.splice(..1, target.iter().cloned());
            break;
        }
        if !seen.insert(first.clone()) {
            break;
        }
        segments.splice(..1, target.iter().cloned());
    }
    segments
}

impl<'ast> Visit<'ast> for EffectLint<'_, 'ast> {
    fn visit_block(&mut self, block: &'ast Block) {
        self.imports
            .push(item_imports(block.stmts.iter().filter_map(
                |stmt| match stmt {
                    Stmt::Item(item) => Some(item),
                    _ => None,
                },
            )));
        self.bindings.push(BTreeSet::new());
        for stmt in &block.stmts {
            if matches!(self.scope, EffectScope::Domain) {
                match stmt {
                    Stmt::Local(local) if local.attrs.iter().any(development_only) => continue,
                    Stmt::Expr(expr, _) if development_expr(expr) => continue,
                    _ => {}
                }
            }
            if !matches!(stmt, Stmt::Item(_)) {
                self.visit_stmt(stmt);
            }
        }
        self.bindings.pop();
        self.imports.pop();
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        syn::visit::visit_local(self, node);
        if let Some(scope) = self.bindings.last_mut() {
            scope.extend(pattern_names(&node.pat));
        }
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.bindings
            .push(node.inputs.iter().flat_map(pattern_names).collect());
        syn::visit::visit_expr_closure(self, node);
        self.bindings.pop();
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.bindings
            .push(pattern_names(&node.pat).into_iter().collect());
        syn::visit::visit_arm(self, node);
        self.bindings.pop();
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.visit_expr(&node.expr);
        self.bindings
            .push(pattern_names(&node.pat).into_iter().collect());
        self.visit_block(&node.body);
        self.bindings.pop();
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.bindings.push(BTreeSet::new());
        self.visit_expr(&node.cond);
        self.visit_block(&node.then_branch);
        self.bindings.pop();
        if let Some((_, otherwise)) = &node.else_branch {
            self.visit_expr(otherwise);
        }
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.bindings.push(BTreeSet::new());
        syn::visit::visit_expr_while(self, node);
        self.bindings.pop();
    }

    fn visit_expr_let(&mut self, node: &'ast syn::ExprLet) {
        syn::visit::visit_expr_let(self, node);
        if let Some(scope) = self.bindings.last_mut() {
            scope.extend(pattern_names(&node.pat));
        }
    }

    // Covers calls and functions passed as values, such as unwrap_or_else(Utc::now).
    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if node.qself.is_none() {
            self.reference(&node.path);
        }
        syn::visit::visit_expr_path(self, node);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        // Instant::elapsed and SystemTime::elapsed read the clock again.
        if call.method == "elapsed"
            && call.args.is_empty()
            && !self.own_elapsed
            && !matches!(unparen(&call.receiver), Expr::Path(p) if p.path.is_ident("self"))
        {
            let (rule, message) = match self.scope {
                EffectScope::Domain => (
                    "domain-impure",
                    "elapsed() reads the clock. Pass in the current time",
                ),
                EffectScope::Model { .. } => (
                    "pure-model",
                    "elapsed() reads the clock. Pass its result as an observation",
                ),
            };
            self.findings.report(call.method.span(), rule, message);
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        // These produce code or text instead of running their input.
        let inert = mac.path.segments.last().is_some_and(|s| {
            ["quote", "quote_spanned", "parse_quote", "stringify"]
                .iter()
                .any(|name| s.ident == name)
        });
        if !inert {
            self.tokens(mac.tokens.clone());
        }
    }
}

fn defines_elapsed(file: &syn::File) -> bool {
    struct Search(bool);
    impl<'ast> Visit<'ast> for Search {
        fn visit_signature(&mut self, sig: &'ast Signature) {
            self.0 |= sig.ident == "elapsed";
        }
    }
    let mut search = Search(false);
    search.visit_file(file);
    search.0
}

fn pattern_names(pattern: &Pat) -> Vec<String> {
    struct Names(Vec<String>);
    impl<'ast> Visit<'ast> for Names {
        fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
            self.0.push(node.ident.to_string());
            syn::visit::visit_pat_ident(self, node);
        }
    }

    let mut names = Names(Vec::new());
    names.visit_pat(pattern);
    names.0
}

fn domain_io(parts: &[&str]) -> bool {
    matches!(
        parts,
        [
            "std" | "tokio",
            "net",
            "TcpListener" | "TcpStream" | "UdpSocket",
            "bind" | "connect"
        ] | ["reqwest", "get"]
            | ["reqwest", "blocking", "get"]
            | ["std", "io", "stdout" | "stderr"]
            | ["std", "process", "exit"]
            | ["std", "env", "set_var" | "remove_var" | "set_current_dir"]
    )
}

fn ambient(parts: &[&str]) -> bool {
    matches!(
        parts,
        ["std", "time", "SystemTime" | "Instant", "now"]
            | ["tokio", "time", "Instant", "now"]
            | ["chrono", "Utc" | "Local", "now" | "today"]
            | ["chrono", "offset" | "prelude", "Utc" | "Local", "now"]
            | ["jiff", "Timestamp" | "Zoned", "now"]
            | ["uuid", "Uuid", "new_v4" | "now_v1" | "now_v6" | "now_v7"]
            | ["ulid", "Ulid", "new"]
            | ["time", "OffsetDateTime", "now_utc" | "now_local"]
            | ["time", "UtcDateTime", "now"]
            | ["std", "thread", "sleep" | "sleep_ms"]
            | [
                "tokio" | "async_std",
                "time" | "task",
                "sleep" | "sleep_until" | "interval" | "interval_at" | "timeout" | "timeout_at"
            ]
            | ["futures_timer", "Delay", "new"]
            | [
                "std",
                "env",
                "var"
                    | "var_os"
                    | "vars"
                    | "vars_os"
                    | "args"
                    | "args_os"
                    | "current_dir"
                    | "current_exe"
                    | "temp_dir"
            ]
            | [
                "rand",
                "random" | "random_range" | "random_bool" | "random_ratio" | "thread_rng" | "rng"
            ]
            | ["rand", "rngs", "OsRng"]
            | [
                "rand",
                "rngs" | "prelude",
                _,
                "from_entropy" | "from_os_rng"
            ]
            | ["rand", "prelude", "random" | "thread_rng" | "rng"]
            | [
                "fastrand",
                "bool"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "usize"
                    | "i32"
                    | "i64"
                    | "f32"
                    | "f64"
                    | "shuffle"
                    | "choice"
                    | "alphanumeric"
            ]
            | ["getrandom", "getrandom" | "fill" | "u32" | "u64"]
            | ["std", "fs", ..]
            | ["tokio", "fs", ..]
            | ["std", "net", "TcpStream" | "UdpSocket", "connect" | "bind"]
            | ["std" | "tokio", "process", "Command", "new"]
            | ["std", "process", "id"]
            | ["std" | "tokio", "io", "stdin"]
    )
}
