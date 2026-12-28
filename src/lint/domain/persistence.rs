mod sql;

use super::design::production;
use crate::lint::{
    Findings, development_expr,
    policy::{ConflictKey, StateTable},
};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use syn::{
    Expr, Lit, LitStr,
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
    };
    lint.visit_file(syntax);
    lint.findings
}

struct Persistence<'a, 'f> {
    /// Each table, and whether the current file may update it.
    tables: Vec<(&'a StateTable, bool)>,
    findings: Findings<'f>,
}

impl Persistence<'_, '_> {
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
                        format!("Update {} through its declared writers", table.name),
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
        visit_local: Local,
        visit_stmt_macro: StmtMacro,
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !development_expr(expr) {
            visit::visit_expr(self, expr);
        }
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
