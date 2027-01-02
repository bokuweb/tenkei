use super::{Design, production, transitions::call_arg};
use crate::lint::{development_expr, domain::Names, pattern_names, unparen};
use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeMap;
use syn::{
    Block, Expr, Member, Pat, Stmt,
    visit::{self, Visit},
};

pub(super) fn check(
    lint: &mut Design<'_>,
    block: &Block,
    public_method: bool,
    owner: Option<&str>,
) {
    Body {
        lint,
        public_method,
        owner,
        guards: Vec::new(),
        copies: BTreeMap::new(),
    }
    .visit_block(block);
}

struct Body<'a, 'b> {
    lint: &'a mut Design<'b>,
    public_method: bool,
    owner: Option<&'a str>,
    /// What the conditions that hold here have inspected on `self`.
    guards: Vec<Guard>,
    /// Locals that hold a copy of a field on `self`.
    copies: BTreeMap<String, String>,
}

/// The field on `self` that this value copies or borrows.
fn copied(expr: &Expr) -> Option<String> {
    match unparen(expr) {
        Expr::Field(field) => own_field(field).map(ToString::to_string),
        Expr::Reference(r) => copied(&r.expr),
        Expr::MethodCall(call) if call.method == "clone" => copied(&call.receiver),
        _ => None,
    }
}

#[derive(PartialEq)]
enum Guard {
    Field(String),
    /// A method on `self` can inspect any field.
    Method,
    /// A local, which matters only when it copies a field.
    Local(String),
}

fn state(name: &syn::Ident) -> bool {
    name == "state" || name == "status" || name == "phase"
}

/// List what an expression inspects on `self`, including inside macros.
fn inspected(expr: &Expr) -> Vec<Guard> {
    struct Reads(Vec<Guard>);
    impl<'ast> Visit<'ast> for Reads {
        fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
            if let Some(name) = own_field(field) {
                self.0.push(Guard::Field(name.to_string()));
            }
            visit::visit_expr_field(self, field);
        }
        fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
            if let Some(name) = node.path.get_ident() {
                self.0.push(Guard::Local(name.to_string()));
            }
        }
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if is_self(&call.receiver) {
                self.0.push(Guard::Method);
            }
            visit::visit_expr_method_call(self, call);
        }
        fn visit_macro(&mut self, mac: &'ast syn::Macro) {
            self.0.extend(mentioned(mac));
        }
        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    }
    let mut reads = Reads(Vec::new());
    reads.visit_expr(expr);
    reads.0
}

/// Macro input has no syntax tree, so look for `self.name`.
fn mentioned(mac: &syn::Macro) -> Vec<Guard> {
    fn scan(tokens: TokenStream, found: &mut Vec<Guard>) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for (i, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(group) => scan(group.stream(), found),
                TokenTree::Ident(this) if this == "self" => {
                    if let [TokenTree::Punct(dot), TokenTree::Ident(name), rest @ ..] =
                        &tokens[i + 1..]
                        && dot.as_char() == '.'
                    {
                        found.push(match rest {
                            [TokenTree::Group(_), ..] => Guard::Method,
                            _ => Guard::Field(name.to_string()),
                        });
                    }
                }
                TokenTree::Ident(name) => found.push(Guard::Local(name.to_string())),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    scan(mac.tokens.clone(), &mut found);
    found
}

fn is_self(expr: &Expr) -> bool {
    matches!(unparen(expr), Expr::Path(path) if path.path.is_ident("self"))
}

fn own_field(field: &syn::ExprField) -> Option<&syn::Ident> {
    match &field.member {
        Member::Named(name) if is_self(&field.base) => Some(name),
        _ => None,
    }
}

/// Whether control never continues after this expression.
fn diverges(expr: &Expr) -> bool {
    match unparen(expr) {
        Expr::Return(_) | Expr::Break(_) | Expr::Continue(_) => true,
        Expr::Block(e) => ends(&e.block),
        Expr::Macro(e) => leaves(&e.mac),
        Expr::Call(_) => call_arg(expr, "Err").is_some(),
        _ => false,
    }
}

fn ends(block: &Block) -> bool {
    match block.stmts.last() {
        Some(Stmt::Expr(expr, _)) => diverges(expr),
        Some(Stmt::Macro(m)) => leaves(&m.mac),
        _ => false,
    }
}

fn leaves(mac: &syn::Macro) -> bool {
    mac.path.segments.last().is_some_and(|s| {
        ["bail", "panic", "unreachable", "todo", "unimplemented"]
            .iter()
            .any(|name| s.ident == name)
    })
}

/// Whether this is a validation whose result tells if the value is acceptable.
fn validation(expr: &Expr, names: &Names) -> bool {
    let (name, args) = match unparen(expr) {
        Expr::Await(e) => return validation(&e.base, names),
        Expr::MethodCall(call)
            if matches!(
                call.method.to_string().as_str(),
                "is_ok" | "is_err" | "ok" | "err"
            ) =>
        {
            return validation(&call.receiver, names);
        }
        Expr::MethodCall(call) => (&call.method, call.args.len()),
        Expr::Call(call) => {
            let Expr::Path(path) = &*call.func else {
                return false;
            };
            let Some(last) = path.path.segments.last() else {
                return false;
            };
            if last.ident == "drop" && call.args.len() == 1 {
                return validation(&call.args[0], names);
            }
            (&last.ident, call.args.len())
        }
        _ => return false,
    };
    let name = name.to_string();
    let verb = |verbs: &[&str]| {
        verbs.iter().any(|verb| {
            name.strip_prefix(verb)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
        })
    };
    // Other functions with these names can act without returning a verdict.
    verb(&["validate", "is_valid"])
        || verb(&["check", "ensure", "verify", "authorize"]) && names.verdict(&name, args)
}

/// Whether the name says that the value is unused. A guard has a meaning of its own.
fn unused(pat: &Pat) -> bool {
    match pat {
        Pat::Wild(_) => true,
        Pat::Ident(name) => name.ident.to_string().starts_with('_'),
        Pat::Type(typed) => unused(&typed.pat),
        _ => false,
    }
}

/// Whether this builds a fixed variant, such as `State::Paid(at)`.
fn variant(expr: &Expr) -> bool {
    matches!(unparen(expr), Expr::Call(call)
    if matches!(&*call.func, Expr::Path(p) if p.path.segments.len() > 1
        && p.path.segments.last().is_some_and(|s| {
            s.ident.to_string().starts_with(char::is_uppercase)
        })))
}

impl Body<'_, '_> {
    /// Whether this field holds the state. A longer name needs an enum type.
    fn state(&self, name: &syn::Ident) -> bool {
        let text = name.to_string();
        state(name)
            || ["_state", "_status", "_phase"]
                .iter()
                .any(|suffix| text.ends_with(suffix))
                && self
                    .owner
                    .and_then(|owner| self.lint.names.field(owner, &text))
                    .is_some_and(|ty| self.lint.names.enums.contains(ty))
    }

    /// Whether a condition that holds here, or this value, inspects the field.
    fn inspects(&self, name: &syn::Ident, guards: &[Guard]) -> bool {
        guards.iter().any(|guard| match guard {
            Guard::Field(field) => name == field,
            Guard::Method => true,
            Guard::Local(local) => self.copies.get(local).is_some_and(|field| name == field),
        })
    }

    fn guard(&mut self, found: Vec<Guard>) {
        for guard in found {
            match guard {
                Guard::Local(name) => {
                    if let Some(field) = self.copies.get(&name) {
                        self.guards.push(Guard::Field(field.clone()));
                    }
                }
                guard => self.guards.push(guard),
            }
        }
    }

    /// Apply a condition to the code it controls, and to the code after it when
    /// one of the branches leaves.
    fn guarded(&mut self, condition: &Expr, leaves: bool, visit: impl FnOnce(&mut Self)) {
        let outer = self.guards.len();
        self.guard(inspected(condition));
        visit(self);
        if !leaves {
            self.guards.truncate(outer);
        }
    }
}

impl<'ast> Visit<'ast> for Body<'_, '_> {
    fn visit_item(&mut self, _: &'ast syn::Item) {}

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        let otherwise = node.else_branch.as_ref();
        let leaves = ends(&node.then_branch) || otherwise.is_some_and(|(_, e)| diverges(e));
        self.guarded(&node.cond, leaves, |body| visit::visit_expr_if(body, node));
    }

    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        let leaves = node.arms.iter().any(|arm| diverges(&arm.body));
        self.guarded(&node.expr, leaves, |body| {
            visit::visit_expr_match(body, node)
        });
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.guarded(&node.cond, false, |body| {
            visit::visit_expr_while(body, node)
        });
    }

    fn visit_expr_try(&mut self, node: &'ast syn::ExprTry) {
        visit::visit_expr_try(self, node);
        self.guard(inspected(&node.expr));
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.segments.last().is_some_and(|s| {
            let name = s.ident.to_string();
            name == "ensure" || name.starts_with("assert") || name.starts_with("debug_assert")
        }) {
            self.guard(mentioned(mac));
        }
    }

    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        let discarded = match stmt {
            Stmt::Local(local) if !production(&local.attrs) => return,
            Stmt::Expr(expr, _) if development_expr(expr) => return,
            Stmt::Expr(expr, Some(_)) => Some(expr),
            Stmt::Local(local) if unused(&local.pat) => {
                local.init.as_ref().map(|i| i.expr.as_ref())
            }
            _ => None,
        };
        if let Some(expr) = discarded
            && validation(expr, self.lint.names)
        {
            self.lint.warn(
                expr,
                "domain-validation-discarded",
                "Handle or propagate the validation result",
            );
        }
        visit::visit_stmt(self, stmt);
        if let Stmt::Local(local) = stmt {
            let field = local.init.as_ref().and_then(|init| copied(&init.expr));
            for name in pattern_names(&local.pat) {
                match &field {
                    Some(field) => self.copies.insert(name, field.clone()),
                    None => self.copies.remove(&name),
                };
            }
        }
    }

    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        if self.public_method
            && let Expr::Field(field) = unparen(&assign.left)
            && let Some(name) = own_field(field)
            && self.state(name)
            && !self.inspects(name, &self.guards)
            && (matches!(
                unparen(&assign.right),
                Expr::Path(_) | Expr::Lit(_) | Expr::Struct(_)
            ) || variant(&assign.right) && !self.inspects(name, &inspected(&assign.right)))
        {
            self.lint.warn(
                field,
                "domain-transition-bypass",
                "This method changes the state without inspecting the current one",
            );
        }
        visit::visit_expr_assign(self, assign);
    }
}
