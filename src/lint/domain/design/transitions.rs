use super::{production, type_name};
use crate::lint::{compound_assignment, development_expr, unparen};
use syn::{
    Block, Expr, FnArg, ImplItem, ItemImpl, Pat, Stmt,
    visit::{self, Visit},
};

fn call_arg<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let Expr::Call(call) = unparen(expr) else {
        return None;
    };
    let Expr::Path(path) = &*call.func else {
        return None;
    };
    if call.args.len() != 1 || path.path.segments.last()?.ident != name {
        return None;
    }
    call.args.first()
}

// Restrict this to a single direct success expression. A validation statement,
// a conversion, or delegation to another function changes the meaning.
pub(super) fn unchecked_try_from(item: &ItemImpl) -> Option<&Expr> {
    let (_, path, _) = item.trait_.as_ref()?;
    if path.segments.last()?.ident != "TryFrom" {
        return None;
    }
    let name = type_name(&item.self_ty)?;
    let mut method = None;
    for member in &item.items {
        match member {
            ImplItem::Type(t)
                if t.ident == "Error"
                    && (matches!(t.ty, syn::Type::Never(_))
                        || type_name(&t.ty).as_deref() == Some("Infallible")) =>
            {
                return None;
            }
            ImplItem::Fn(f) if f.sig.ident == "try_from" && production(&f.attrs) => {
                method = Some(f)
            }
            _ => {}
        }
    }
    let method = method?;
    let FnArg::Typed(arg) = method.sig.inputs.first()? else {
        return None;
    };
    let Pat::Ident(input) = &*arg.pat else {
        return None;
    };
    let [Stmt::Expr(expr, _)] = method.block.stmts.as_slice() else {
        return None;
    };
    let output = match expr {
        Expr::Return(ret) => ret.expr.as_deref()?,
        _ => expr,
    };
    let wrapped = call_arg(output, "Ok")?;
    let value = match wrapped {
        Expr::Struct(s)
            if s.fields.len() == 1
                && s.rest.is_none()
                && (s.path.is_ident("Self") || s.path.is_ident(name.as_str())) =>
        {
            &s.fields.first()?.expr
        }
        _ => call_arg(wrapped, "Self").or_else(|| call_arg(wrapped, &name))?,
    };
    matches!(unparen(value), Expr::Path(p) if p.path.is_ident(&input.ident)).then_some(wrapped)
}

fn writes_self(expr: &Expr) -> bool {
    let lhs = match unparen(expr) {
        Expr::Assign(a) => &a.left,
        Expr::Binary(b) if compound_assignment(&b.op) => &b.left,
        _ => return false,
    };
    let mut place = unparen(lhs);
    loop {
        place = match place {
            Expr::Field(f) => unparen(&f.base),
            Expr::Index(i) => unparen(&i.expr),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => unparen(&u.expr),
            Expr::Path(p) => return p.path.is_ident("self"),
            _ => return false,
        }
    }
}

#[derive(Default)]
struct Failure(bool);

impl<'ast> Visit<'ast> for Failure {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if self.0 || development_expr(expr) {
            return;
        }
        match expr {
            Expr::Try(_) => self.0 = true,
            Expr::Return(ret)
                if ret
                    .expr
                    .as_deref()
                    .is_some_and(|e| call_arg(e, "Err").is_some()) =>
            {
                self.0 = true
            }
            // These have a separate return or question-mark boundary.
            Expr::Closure(_) | Expr::Async(_) | Expr::TryBlock(_) | Expr::Const(_) => {}
            _ => visit::visit_expr(self, expr),
        }
    }
    fn visit_item(&mut self, _: &'ast syn::Item) {}
}

// Consider only unconditional top-level writes and strictly later statements.
// A failed RHS such as self.value = validate()? has not yet changed self.
pub(super) fn write_before_failure(body: &Block) -> Option<&Expr> {
    let mut write = None;
    for stmt in &body.stmts {
        let expr = match stmt {
            Stmt::Expr(e, _) if !development_expr(e) => e,
            Stmt::Local(l) if production(&l.attrs) => {
                let Some(init) = &l.init else { continue };
                &init.expr
            }
            _ => continue,
        };
        if write.is_some() {
            let mut failure = Failure::default();
            failure.visit_expr(expr);
            if failure.0 || (matches!(stmt, Stmt::Expr(_, None)) && call_arg(expr, "Err").is_some())
            {
                return write;
            }
        }
        if write.is_none() && writes_self(expr) {
            write = Some(expr);
        }
    }
    None
}
