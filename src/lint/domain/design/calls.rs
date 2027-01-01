//! Find calls whose argument names show that two arguments changed places.
use super::{Design, production};
use crate::lint::{development_expr, domain::Function, unparen};
use syn::{
    Block, Expr, Member, Stmt,
    punctuated::Punctuated,
    visit::{self, Visit},
};

pub(super) fn check(lint: &mut Design<'_>, block: &Block, function: &str, owner: Option<&str>) {
    if exchanges(function) {
        return;
    }
    Calls {
        lint,
        function,
        owner,
    }
    .visit_block(block);
}

struct Calls<'a, 'b> {
    lint: &'a mut Design<'b>,
    function: &'a str,
    owner: Option<&'a str>,
}

/// The name a reader would use for this argument.
fn label(expr: &Expr) -> Option<String> {
    match unparen(expr) {
        Expr::Path(p) => p.path.get_ident().map(ToString::to_string),
        Expr::Reference(r) => label(&r.expr),
        Expr::Field(f) => match &f.member {
            Member::Named(name) => Some(name.to_string()),
            Member::Unnamed(_) => None,
        },
        Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => label(&u.expr),
        Expr::Try(t) => label(&t.expr),
        Expr::Cast(c) => label(&c.expr),
        Expr::MethodCall(call) if call.args.is_empty() => {
            match call.method.to_string().as_str() {
                "clone" | "to_owned" | "to_string" | "to_vec" | "into" | "copied" | "cloned"
                | "as_ref" | "as_str" | "as_slice" | "as_bytes" => label(&call.receiver),
                // A getter has the name of its field.
                getter => Some(getter.to_owned()),
            }
        }
        _ => None,
    }
}

/// Reversing these operands is an ordinary way to invert an operation. A name
/// with a digit is a position, such as a matrix element.
fn symmetric(name: &str) -> bool {
    name.len() == 1
        || name.contains(|c: char| c.is_ascii_digit())
        || matches!(name, "left" | "right" | "lhs" | "rhs" | "other")
}

/// Whether the enclosing function says that it exchanges values.
fn exchanges(function: &str) -> bool {
    [
        "reverse",
        "revert",
        "swap",
        "flip",
        "invert",
        "inverse",
        "transpose",
        "rotate",
        "mirror",
        "undo",
        "reply",
        "opposite",
    ]
    .iter()
    .any(|word| function.contains(word))
}

fn swapped<'a>(function: &'a Function, args: &[Option<String>]) -> Option<(&'a str, &'a str)> {
    let params = &function.params;
    for (i, (first, ty)) in params.iter().enumerate() {
        for (j, (second, other)) in params.iter().enumerate().skip(i + 1) {
            if ty == other
                && !symmetric(first)
                && !symmetric(second)
                && args[i].as_ref() == Some(second)
                && args[j].as_ref() == Some(first)
            {
                return Some((first, second));
            }
        }
    }
    None
}

impl Calls<'_, '_> {
    fn call(
        &mut self,
        name: &syn::Ident,
        args: &Punctuated<Expr, syn::Token![,]>,
        matches: impl Fn(&Function) -> bool,
    ) {
        // A function that calls itself with reversed arguments does so on purpose.
        if name == self.function {
            return;
        }
        let Some(functions) = self.lint.names.functions.get(&name.to_string()) else {
            return;
        };
        let labels: Vec<_> = args.iter().map(label).collect();
        let mut found = None;
        // Types are matched by name, so every candidate has to agree.
        for function in functions
            .iter()
            .filter(|f| f.params.len() == args.len() && matches(f))
        {
            let Some(pair) = swapped(function, &labels) else {
                return;
            };
            found = Some(pair);
        }
        if let Some((first, second)) = found {
            let message =
                format!("{name} takes {first} before {second}. Check the order of these arguments");
            self.lint.warn(name, "domain-swapped-arguments", &message);
        }
    }
}

impl<'ast> Visit<'ast> for Calls<'_, '_> {
    /// Only locals count. A reply exchanges the fields of its request on purpose.
    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        let ty = node.path.segments.last().map(|s| s.ident.to_string());
        let ty = match ty.as_deref() {
            Some("Self") => self.owner.map(ToOwned::to_owned),
            _ => ty,
        };
        let fields: Vec<_> = node
            .fields
            .iter()
            .filter_map(|field| match (&field.member, unparen(&field.expr)) {
                (Member::Named(name), Expr::Path(value)) => {
                    Some((name, name.to_string(), value.path.get_ident()?.to_string()))
                }
                _ => None,
            })
            .collect();
        for (i, (span, first, value)) in fields.iter().enumerate() {
            for (_, second, other) in &fields[i + 1..] {
                if value == second
                    && other == first
                    && !symmetric(first)
                    && !symmetric(second)
                    && let Some(ty) = &ty
                    && let Some(known) = self.lint.names.field(ty, first)
                    && self.lint.names.field(ty, second) == Some(known)
                {
                    let message = format!(
                        "{first} is set to {second} and {second} to {first}. Check these fields"
                    );
                    self.lint.warn(*span, "domain-swapped-arguments", &message);
                }
            }
        }
        visit::visit_expr_struct(self, node);
    }

    fn visit_item(&mut self, _: &'ast syn::Item) {}

    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        match stmt {
            Stmt::Local(local) if !production(&local.attrs) => {}
            Stmt::Expr(expr, _) if development_expr(expr) => {}
            _ => visit::visit_stmt(self, stmt),
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(callee) = unparen(&call.func)
            && callee.qself.is_none()
        {
            let mut parts = callee.path.segments.iter().rev();
            if let Some(name) = parts.next() {
                let owner = parts.next().map(|part| part.ident.to_string());
                let owner = match owner.as_deref() {
                    Some("Self") => self.owner,
                    // Modules are lowercase and free functions have no owner.
                    Some(o) if o.starts_with(char::is_uppercase) => Some(o),
                    _ => None,
                };
                self.call(&name.ident, &call.args, |f| {
                    !f.method && f.owner.as_deref() == owner
                });
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.call(&call.method, &call.args, |f| f.method);
        visit::visit_expr_method_call(self, call);
    }
}
