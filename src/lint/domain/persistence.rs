mod sql;

use super::design::production;
use crate::lint::{
    Findings, Level, count_names, development_expr,
    model::expand_macros,
    pattern_names,
    policy::{ConflictKey, StateTable},
    unparen,
};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use syn::{
    Expr, Lit, LitStr, Pat, Stmt,
    spanned::Spanned,
    visit::{self, Visit},
};

/// Resolve each table's writers so relative, absolute and linked paths compare equal.
pub(super) fn writers(tables: &[StateTable]) -> Result<Vec<Vec<PathBuf>>, Box<dyn Error>> {
    if tables.is_empty() {
        return Err(
            "tenkei.toml: --domain-persistence needs at least one [lint.state-tables.<name>]"
                .into(),
        );
    }
    tables
        .iter()
        .map(|table| {
            table
                .writers
                .iter()
                .map(|path| {
                    fs::canonicalize(path).map_err(|e| {
                        format!("tenkei.toml: writer '{path}' of '{}': {e}", table.name).into()
                    })
                })
                .collect()
        })
        .collect()
}

pub(super) fn check<'f>(
    syntax: &syn::File,
    path: &Path,
    tables: &[StateTable],
    writers: &[Vec<PathBuf>],
    shared: &Constants,
    findings: Findings<'f>,
) -> Findings<'f> {
    let mut lint = Persistence {
        tables: tables
            .iter()
            .zip(writers)
            .map(|(table, writers)| (table, writers.iter().any(|w| path.starts_with(w))))
            .collect(),
        findings,
        discarded: false,
        guarded: Vec::new(),
        constants: shared.clone(),
        locals: BTreeMap::new(),
        results: BTreeSet::new(),
        counted: false,
    };
    // A name defined in this file takes precedence over one from another file.
    lint.constants.extend(constants(syntax, tables));
    // A macro such as tokio::spawn's wrappers can hold whole blocks of code.
    let mut expanded = syntax.clone();
    expand_macros(&mut expanded, holds_code);
    lint.visit_file(&expanded);
    lint.findings
}

/// Whether one of the arguments is a block or a closure. SQL pieces that a macro joins
/// with `+` stay as they are.
fn holds_code(arguments: &Expr) -> bool {
    let Expr::Array(arguments) = arguments else {
        return false;
    };
    let code = |expr: &Expr| matches!(expr, Expr::Async(_) | Expr::Block(_) | Expr::Closure(_));
    arguments.elems.iter().any(code)
        && !arguments
            .elems
            .iter()
            .any(|expr| matches!(expr, Expr::Binary(_)))
}

/// Tables whose guarded changes a constant holds, by the constant's name.
pub(super) type Constants = BTreeMap<String, Vec<String>>;

/// Read the constants of one file. They can follow the functions that use them.
pub(super) fn constants(syntax: &syn::File, tables: &[StateTable]) -> Constants {
    let mut lint = Persistence {
        tables: tables.iter().map(|table| (table, true)).collect(),
        findings: Findings {
            file: "",
            diagnostics: Vec::new(),
        },
        discarded: false,
        guarded: Vec::new(),
        constants: BTreeMap::new(),
        locals: BTreeMap::new(),
        results: BTreeSet::new(),
        counted: false,
    };
    let mut values = Values(Vec::new());
    values.visit_file(syntax);
    let mut found = Constants::new();
    for (name, value) in values.0 {
        lint.visit_expr(value);
        found.entry(name).or_default().append(&mut lint.guarded);
    }
    found
}

/// Combine the constants of several files. Names with different contents are ambiguous.
pub(super) fn shared<'a>(
    files: impl Iterator<Item = &'a syn::File>,
    tables: &[StateTable],
) -> Constants {
    let mut all = BTreeMap::<String, Option<Vec<String>>>::new();
    for file in files {
        for (name, tables) in constants(file, tables) {
            all.entry(name)
                .and_modify(|known| {
                    if known.as_ref() != Some(&tables) {
                        *known = None;
                    }
                })
                .or_insert(Some(tables));
        }
    }
    all.into_iter()
        .filter_map(|(name, tables)| Some((name, tables?)))
        .collect()
}

struct Persistence<'a, 'f> {
    /// Each table, and whether the current file may update it.
    tables: Vec<(&'a StateTable, bool)>,
    findings: Findings<'f>,
    /// Whether the enclosing statement drops the number of changed rows.
    discarded: bool,
    /// Tables whose guarded changes were read so far.
    guarded: Vec<String>,
    /// Constants and locals that hold a guarded change, with its tables.
    constants: Constants,
    locals: BTreeMap<String, Vec<String>>,
    /// Locals that hold the result of a change and are mentioned only once.
    results: BTreeSet<String>,
    /// Whether the current function reads the row count from the connection.
    counted: bool,
}

/// Every constant in a file outside of development-only code.
struct Values<'a>(Vec<(String, &'a Expr)>);

impl<'ast> Visit<'ast> for Values<'ast> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.0.push((item.ident.to_string(), &item.expr));
    }
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.0.push((item.ident.to_string(), &item.expr));
    }
    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        self.0.push((item.ident.to_string(), &item.expr));
    }
}

/// Whether evaluating this already sends its SQL to the database.
fn runs(expr: &Expr) -> bool {
    struct Runs(bool);
    impl<'ast> Visit<'ast> for Runs {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            let name = call.method.to_string();
            self.0 |= name.starts_with("execute")
                || name.starts_with("fetch")
                || name.starts_with("query")
                || name == "batch_execute";
            visit::visit_expr_method_call(self, call);
        }
        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    }
    let mut runs = Runs(false);
    runs.visit_expr(expr);
    runs.0
}

/// Whether the code reads the row count from the connection instead of the result.
fn counts_on_connection(body: &syn::Block) -> bool {
    struct Counts(bool);
    impl<'ast> Visit<'ast> for Counts {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.0 |= call.method == "affected_rows" || call.method == "changes";
            visit::visit_expr_method_call(self, call);
        }
    }
    let mut counts = Counts(false);
    counts.visit_block(body);
    counts.0
}

/// How often code mentions a name before a new local hides it, including inside macros
/// and format strings.
fn mentions(stmts: &[Stmt], name: &str) -> usize {
    let mut names = BTreeMap::new();
    for stmt in stmts {
        if let Stmt::Local(local) = stmt
            && pattern_names(&local.pat).iter().any(|other| other == name)
        {
            if let Some(init) = &local.init {
                count_names(init.expr.to_token_stream(), &mut names);
            }
            break;
        }
        count_names(stmt.to_token_stream(), &mut names);
    }
    names.get(name).copied().unwrap_or(0)
}

/// Whether a pattern names nothing that the code reads.
fn ignores(pat: &Pat) -> bool {
    match pat {
        Pat::Wild(_) => true,
        Pat::Ident(name) => name.ident.to_string().starts_with('_'),
        Pat::Type(typed) => ignores(&typed.pat),
        _ => false,
    }
}

/// Whether a pattern on the result distinguishes only success from failure.
fn hides_count(pat: &Pat) -> bool {
    match pat {
        Pat::TupleStruct(p) if p.path.is_ident("Ok") => p.elems.iter().all(ignores),
        Pat::TupleStruct(p) => p.path.is_ident("Err"),
        _ => ignores(pat),
    }
}

/// `.map(|_| ..)`, `.map(drop)`, `.and_then(|_| ..)`, `.is_ok()` and `.is_err()` ignore
/// the row count.
fn drops_value(call: &syn::ExprMethodCall) -> bool {
    call.method == "is_ok"
        || call.method == "is_err"
        || (call.method == "map" || call.method == "and_then")
            && match call.args.first() {
                Some(Expr::Closure(c)) => c.inputs.first().is_some_and(ignores),
                Some(Expr::Path(p)) => p.path.segments.last().is_some_and(|s| s.ident == "drop"),
                _ => false,
            }
}

fn unchecked(findings: &mut Findings<'_>, span: proc_macro2::Span, table: &str) {
    findings.emit(
        Level::Warning,
        span,
        "domain-unchecked-update",
        format!(
            "Check the number of changed {table} rows. Zero means that a guard rejected the write"
        ),
    );
}

impl Persistence<'_, '_> {
    /// Whether this runs a statement and leaves the changed rows as its only result.
    fn executes(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Try(e) => self.executes(&e.expr),
            Expr::Await(e) => self.executes(&e.base),
            Expr::Path(path) => path
                .path
                .get_ident()
                .is_some_and(|name| self.results.contains(&name.to_string())),
            Expr::Call(call) => {
                let Expr::Path(callee) = &*call.func else {
                    return false;
                };
                let name = callee.path.segments.last().map(|s| s.ident.to_string());
                match name.as_deref() {
                    Some("drop") => call.args.first().is_some_and(|arg| self.executes(arg)),
                    Some("timeout" | "timeout_at") => {
                        call.args.len() == 2 && self.executes(&call.args[1])
                    }
                    _ => false,
                }
            }
            Expr::MethodCall(call) => match call.method.to_string().as_str() {
                "execute" | "execute_raw" | "execute_typed" | "execute_unprepared"
                | "fetch_optional" | "fetch_all" | "query" | "query_opt" | "simple_query" => true,
                // Errors pass through these, and the row count stays as it is.
                "rows_affected" | "unwrap" | "expect" | "map_err" | "or_else" | "inspect_err"
                | "context" | "with_context" | "wrap_err" | "wrap_err_with" | "into_diagnostic"
                | "change_context" | "timeout" | "ok" => self.executes(&call.receiver),
                // Observability adapters return the same result.
                name if ["trace", "instrument", "log", "boxed", "current_span"]
                    .iter()
                    .any(|part| name.contains(part)) =>
                {
                    self.executes(&call.receiver)
                }
                _ => drops_value(call) && self.executes(&call.receiver),
            },
            _ => false,
        }
    }

    /// Visit a function whose connection may report the number of changed rows.
    fn function(&mut self, body: &syn::Block, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.counted, counts_on_connection(body));
        visit(self);
        self.counted = outer;
    }

    fn unchecked(&mut self, span: proc_macro2::Span, table: &str) {
        if !self.counted {
            unchecked(&mut self.findings, span, table);
        }
    }

    fn statement(&mut self, span: proc_macro2::Span, text: &str) {
        let tokens = sql::parse(text);
        for (table, writer) in self.tables.clone() {
            if let Some(key) = &table.conflict_key
                && sql::wrong_conflict_key(&tokens, &table.name.to_lowercase(), key)
            {
                self.findings.report(
                    span,
                    "domain-conflict-key",
                    match key {
                        ConflictKey::Columns(columns) => format!(
                            "Handle conflicts on {} with ON CONFLICT ({})",
                            table.name,
                            columns.join(", ")
                        ),
                        ConflictKey::Any => format!(
                            "Handle all conflicts on {} with ON CONFLICT DO NOTHING",
                            table.name
                        ),
                    },
                );
            }
            for missing in sql::updates(&tokens, &table.name, &table.guards) {
                if !writer {
                    self.findings.report(
                        span,
                        "domain-persistence-bypass",
                        format!("Change {} through its declared writers", table.name),
                    );
                }
                if !missing.is_empty() {
                    self.findings.report(
                        span,
                        "domain-unguarded-update",
                        format!(
                            "Compare these {} columns with their expected values in WHERE: {}",
                            table.name,
                            missing.join(", ")
                        ),
                    );
                } else {
                    self.guarded.push(table.name.clone());
                    if self.discarded {
                        self.unchecked(span, &table.name);
                    }
                }
            }
        }
    }

    // Macro input has no syntax tree. Join the pieces of one SQL string, which
    // SQLx separates with `+` and `concat!` with commas.
    fn tokens(&mut self, tokens: TokenStream, separator: char) {
        let mut pending: Option<LitStr> = None;
        let mut joined = false;
        let mut attribute = false;
        let mut concat = false;
        for token in tokens {
            let after_hash = std::mem::take(&mut attribute);
            match token {
                TokenTree::Literal(literal) => {
                    if let Lit::Str(text) = Lit::new(literal) {
                        pending = Some(match pending.take() {
                            Some(first) if joined => {
                                LitStr::new(&(first.value() + &text.value()), first.span())
                            }
                            previous => {
                                self.literal(previous);
                                text
                            }
                        });
                        joined = false;
                        continue;
                    }
                }
                TokenTree::Punct(punct) if punct.as_char() == separator => {
                    joined = pending.is_some();
                    continue;
                }
                TokenTree::Punct(punct) => {
                    attribute = punct.as_char() == '#';
                    concat &= punct.as_char() == '!';
                }
                TokenTree::Group(group) => {
                    if !(after_hash && group.delimiter() == Delimiter::Bracket) {
                        self.tokens(group.stream(), if concat { ',' } else { '+' });
                    }
                }
                TokenTree::Ident(ident) => concat = ident == "concat",
            }
            self.literal(pending.take());
        }
        self.literal(pending);
    }

    /// Remember a result that the rest of the block mentions once.
    fn hold(&mut self, local: &syn::Local, rest: &[Stmt]) {
        for name in pattern_names(&local.pat) {
            self.results.remove(&name);
        }
        let Some(init) = &local.init else { return };
        let Pat::Ident(pat) = &local.pat else { return };
        let name = pat.ident.to_string();
        if !self.executes(&init.expr) || mentions(rest, &name) != 1 {
            return;
        }
        let mut read = Self {
            tables: self.tables.clone(),
            findings: Findings {
                file: "",
                diagnostics: Vec::new(),
            },
            discarded: false,
            guarded: Vec::new(),
            constants: self.constants.clone(),
            locals: self.locals.clone(),
            results: BTreeSet::new(),
            counted: false,
        };
        read.visit_expr(&init.expr);
        if !read.guarded.is_empty() {
            self.locals.insert(name.clone(), read.guarded);
            self.results.insert(name);
        }
    }

    fn literal(&mut self, text: Option<LitStr>) {
        if let Some(text) = text {
            self.statement(text.span(), &text.value());
        }
    }
}

// Includes runtime wrappers such as #[tokio::test].
fn test(attr: &syn::Attribute) -> bool {
    attr.path()
        .segments
        .last()
        .is_some_and(|s| s.ident == "test")
}

macro_rules! skip_development {
    ($($visit:ident: $node:ident),* $(,)?) => {$(
        fn $visit(&mut self, node: &'ast syn::$node) {
            if production(&node.attrs) && !node.attrs.iter().any(test) {
                visit::$visit(self, node);
            }
        }
    )*};
}

impl<'ast> Visit<'ast> for Persistence<'_, '_> {
    skip_development! {
        visit_item_const: ItemConst,
        visit_item_impl: ItemImpl,
        visit_item_macro: ItemMacro,
        visit_item_mod: ItemMod,
        visit_item_static: ItemStatic,
        visit_item_trait: ItemTrait,
        visit_impl_item_const: ImplItemConst,
        visit_trait_item_const: TraitItemConst,
        visit_trait_item_fn: TraitItemFn,
        visit_stmt_macro: StmtMacro,
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if production(&node.attrs) && !node.attrs.iter().any(test) {
            self.function(&node.block, |lint| visit::visit_item_fn(lint, node));
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if production(&node.attrs) && !node.attrs.iter().any(test) {
            self.function(&node.block, |lint| visit::visit_impl_item_fn(lint, node));
        }
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !development_expr(expr) {
            let outer = self.discarded;
            if let Expr::MethodCall(call) = expr
                && drops_value(call)
                && self.executes(&call.receiver)
            {
                self.discarded = true;
                self.visit_expr(&call.receiver);
                // The closure returns a new result, which the caller may still read.
                for arg in &call.args {
                    self.discarded =
                        outer && matches!(arg, Expr::Closure(c) if self.executes(&c.body));
                    self.visit_expr(arg);
                }
            } else if let Expr::MethodCall(call) = expr
                && ["execute_batch", "batch_execute", "exec_drop", "query_drop"]
                    .iter()
                    .any(|name| call.method == name)
            {
                // These never return a row count.
                self.discarded = true;
                visit::visit_expr(self, expr);
            } else {
                visit::visit_expr(self, expr);
            }
            self.discarded = outer;
        }
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        let outer = (self.locals.clone(), self.results.clone());
        for (i, stmt) in block.stmts.iter().enumerate() {
            self.visit_stmt(stmt);
            if let Stmt::Local(local) = stmt {
                self.hold(local, &block.stmts[i + 1..]);
            }
        }
        (self.locals, self.results) = outer;
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        let read = self.guarded.len();
        self.visit_expr(&node.expr);
        let tables = self.guarded.split_off(read);
        let outer = self.locals.clone();
        if !runs(&node.expr) {
            for name in pattern_names(&node.pat) {
                self.locals.insert(name, tables.clone());
            }
        }
        self.visit_block(&node.body);
        self.locals = outer;
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !production(&local.attrs) {
            return;
        }
        let read = self.guarded.len();
        visit::visit_local(self, local);
        // The rows that a statement returns are not SQL.
        let mut tables = self.guarded.split_off(read);
        if local.init.as_ref().is_some_and(|init| runs(&init.expr)) {
            tables.clear();
        }
        for name in pattern_names(&local.pat) {
            self.locals.insert(name, tables.clone());
        }
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if self.discarded
            && let Some(part) = node.path.segments.last()
        {
            let name = part.ident.to_string();
            let local = node.path.get_ident().and_then(|_| self.locals.get(&name));
            let tables = local.or_else(|| self.constants.get(&name)).cloned();
            for table in tables.into_iter().flatten() {
                self.unchecked(node.span(), &table);
            }
        }
    }

    // Each statement decides for itself, including those inside a closure.
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        let discarded = match stmt {
            Stmt::Expr(expr, Some(_)) => self.executes(expr),
            Stmt::Local(local) if hides_count(&local.pat) => local
                .init
                .as_ref()
                .is_some_and(|init| self.executes(&init.expr)),
            _ => false,
        };
        let outer = std::mem::replace(&mut self.discarded, discarded);
        visit::visit_stmt(self, stmt);
        self.discarded = outer;
    }

    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        let discarded =
            node.arms.iter().all(|arm| hides_count(&arm.pat)) && self.executes(&node.expr);
        let outer = std::mem::replace(&mut self.discarded, discarded);
        self.visit_expr(&node.expr);
        self.discarded = outer;
        for arm in &node.arms {
            self.visit_arm(arm);
        }
    }

    fn visit_expr_let(&mut self, node: &'ast syn::ExprLet) {
        let discarded = hides_count(&node.pat) && self.executes(&node.expr);
        let outer = std::mem::replace(&mut self.discarded, discarded);
        visit::visit_expr_let(self, node);
        self.discarded = outer;
    }

    // Documentation is an attribute with a string value.
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}

    fn visit_lit_str(&mut self, text: &'ast LitStr) {
        self.statement(text.span(), &text.value());
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let concat = mac
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "concat");
        self.tokens(mac.tokens.clone(), if concat { ',' } else { '+' });
    }
}
