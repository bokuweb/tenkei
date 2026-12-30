use super::{production, type_name};
use crate::lint::unparen;
use syn::{Expr, FnArg, ImplItem, ItemImpl, Pat, Stmt};

pub(super) fn call_arg<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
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
