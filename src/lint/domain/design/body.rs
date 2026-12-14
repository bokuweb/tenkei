use super::{Design, production};
use crate::lint::{development_expr, unparen};
use syn::{
    Block, Expr, Member, Pat, Stmt,
    visit::{self, Visit},
};

pub(super) fn check(lint: &mut Design<'_>, block: &Block, public_method: bool) {
    Body {
        lint,
        public_method,
    }
    .visit_block(block);
}

struct Body<'a, 'b> {
    lint: &'a mut Design<'b>,
    public_method: bool,
}

fn validation(expr: &Expr) -> bool {
    let name = match unparen(expr) {
        Expr::MethodCall(call)
            if matches!(
                call.method.to_string().as_str(),
                "is_ok" | "is_err" | "ok" | "err"
            ) =>
        {
            return validation(&call.receiver);
        }
        Expr::MethodCall(call) => &call.method,
        Expr::Call(call) => {
            let Expr::Path(path) = &*call.func else {
                return false;
            };
            let Some(last) = path.path.segments.last() else {
                return false;
            };
            &last.ident
        }
        _ => return false,
    };
    name == "validate" || name.to_string().starts_with("validate_")
}

impl<'ast> Visit<'ast> for Body<'_, '_> {
    fn visit_item(&mut self, _: &'ast syn::Item) {}

    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        let discarded = match stmt {
            Stmt::Local(local) if !production(&local.attrs) => return,
            Stmt::Expr(expr, _) if development_expr(expr) => return,
            Stmt::Expr(expr, Some(_)) => Some(expr),
            Stmt::Local(local) if matches!(local.pat, Pat::Wild(_)) => {
                local.init.as_ref().map(|i| i.expr.as_ref())
            }
            _ => None,
        };
        if let Some(expr) = discarded
            && validation(expr)
        {
            self.lint.warn(
                expr,
                "domain-validation-discarded",
                "Handle or propagate the validation result",
            );
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        if self.public_method
            && let Expr::Field(field) = unparen(&assign.left)
            && matches!(unparen(&field.base),Expr::Path(path) if path.path.is_ident("self"))
            && let Member::Named(name) = &field.member
            && (name == "state" || name == "status")
            && matches!(
                unparen(&assign.right),
                Expr::Path(_) | Expr::Lit(_) | Expr::Struct(_)
            )
        {
            self.lint.warn(
                field,
                "domain-transition-bypass",
                "Check that this direct state change enforces the transition rules",
            );
        }
        visit::visit_expr_assign(self, assign);
    }
}
