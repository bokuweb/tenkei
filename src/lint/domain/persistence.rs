mod sql;

use super::design::production;
use crate::lint::{
    Findings, Level, development_expr, pattern_names,
    policy::{ConflictKey, StateTable},
    unparen,
};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::{
    collections::BTreeMap,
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
        constants: BTreeMap::new(),
        locals: BTreeMap::new(),
    };
    // A constant can follow the function that uses it, so collect them first.
    let mut constants = Constants(Vec::new());
    constants.visit_file(syntax);
    for (name, value) in constants.0 {
        let tables = lint.quietly(value);
        lint.constants.entry(name).or_default().extend(tables);
    }
    lint.visit_file(syntax);
    lint.findings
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
    constants: BTreeMap<String, Vec<String>>,
    locals: BTreeMap<String, Vec<String>>,
}

/// Every constant in a file outside of development-only code.
struct Constants<'a>(Vec<(String, &'a Expr)>);

impl<'ast> Visit<'ast> for Constants<'ast> {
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

/// Whether this runs a statement and leaves the changed rows as its only result.
fn executes(expr: &Expr) -> bool {
    match unparen(expr) {
        Expr::Try(e) => executes(&e.expr),
        Expr::Await(e) => executes(&e.base),
        Expr::MethodCall(call) => match call.method.to_string().as_str() {
            "execute" | "fetch_optional" | "fetch_all" => true,
            "unwrap" | "expect" | "map_err" | "context" | "with_context" | "ok" => {
                executes(&call.receiver)
            }
            _ => drops_value(call) && executes(&call.receiver),
        },
        _ => false,
    }
}

/// `.map(|_| ..)` ignores the row count.
fn drops_value(call: &syn::ExprMethodCall) -> bool {
    call.method == "map"
        && matches!(call.args.first(), Some(Expr::Closure(c)) if matches!(c.inputs.first(), Some(Pat::Wild(_))))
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
    /// Read the guarded changes in a value without reporting them.
    fn quietly(&mut self, value: &Expr) -> Vec<String> {
        let reported = self.findings.diagnostics.len();
        self.visit_expr(value);
        self.findings.diagnostics.truncate(reported);
        std::mem::take(&mut self.guarded)
    }

    fn statement(&mut self, span: proc_macro2::Span, text: &str) {
        let tokens = sql::parse(text);
        for (table, writer) in &self.tables {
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
                        unchecked(&mut self.findings, span, &table.name);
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
        visit_item_fn: ItemFn,
        visit_item_impl: ItemImpl,
        visit_item_macro: ItemMacro,
        visit_item_mod: ItemMod,
        visit_item_static: ItemStatic,
        visit_item_trait: ItemTrait,
        visit_impl_item_const: ImplItemConst,
        visit_impl_item_fn: ImplItemFn,
        visit_trait_item_const: TraitItemConst,
        visit_trait_item_fn: TraitItemFn,
        visit_stmt_macro: StmtMacro,
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !development_expr(expr) {
            let outer = self.discarded;
            self.discarded |=
                matches!(expr, Expr::MethodCall(call) if drops_value(call)) && executes(expr);
            visit::visit_expr(self, expr);
            self.discarded = outer;
        }
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        let outer = self.locals.clone();
        visit::visit_block(self, block);
        self.locals = outer;
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !production(&local.attrs) {
            return;
        }
        let read = self.guarded.len();
        visit::visit_local(self, local);
        let tables = self.guarded.split_off(read);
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
            let tables = local.or_else(|| self.constants.get(&name));
            for table in tables.into_iter().flatten() {
                unchecked(&mut self.findings, node.span(), table);
            }
        }
    }

    // Each statement decides for itself, including those inside a closure.
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        let discarded = match stmt {
            Stmt::Expr(expr, Some(_)) => executes(expr),
            Stmt::Local(local) if matches!(local.pat, Pat::Wild(_)) => {
                local.init.as_ref().is_some_and(|i| executes(&i.expr))
            }
            _ => false,
        };
        let outer = std::mem::replace(&mut self.discarded, discarded);
        visit::visit_stmt(self, stmt);
        self.discarded = outer;
    }

    fn visit_expr_let(&mut self, node: &'ast syn::ExprLet) {
        let error = matches!(&*node.pat, Pat::TupleStruct(p) if p.path.is_ident("Err"));
        let outer = std::mem::replace(&mut self.discarded, error && executes(&node.expr));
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
