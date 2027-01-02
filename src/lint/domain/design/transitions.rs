use super::{production, type_name};
use crate::lint::domain::{unchanged, wrapped};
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

// Restrict this to a single direct success expression. A validation statement
// or delegation to another function changes the meaning.
pub(super) fn unchecked_conversion(item: &ItemImpl) -> Option<&Expr> {
    let (_, path, _) = item.trait_.as_ref()?;
    let (error, function) = match path.segments.last()?.ident.to_string().as_str() {
        "TryFrom" => ("Error", "try_from"),
        "FromStr" => ("Err", "from_str"),
        _ => return None,
    };
    let name = type_name(&item.self_ty)?;
    let mut method = None;
    for member in &item.items {
        match member {
            ImplItem::Type(t)
                if t.ident == error
                    && (matches!(t.ty, syn::Type::Never(_))
                        || type_name(&t.ty).as_deref() == Some("Infallible")) =>
            {
                return None;
            }
            ImplItem::Fn(f) if f.sig.ident == function && production(&f.attrs) => method = Some(f),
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
    let result = call_arg(output, "Ok")?;
    unchanged(wrapped(result, &name)?, &input.ident).then_some(result)
}
