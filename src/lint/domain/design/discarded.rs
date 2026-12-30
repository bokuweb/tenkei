//! Find methods whose object is always thrown away when they fail.
//!
//! A parser or a total that a function starts from nothing disappears together
//! with the error, so nobody can see it half updated.
use super::{production, type_name};
use crate::lint::{domain::Names, unparen};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Block, Expr, Pat, Signature, Stmt, Token, Visibility,
    parse::Parser,
    punctuated::Punctuated,
    visit::{self, Visit},
};

/// A type and the name of one of its methods.
type Method = (String, String);

#[derive(Default)]
struct Calls {
    owner: Option<String>,
    /// The method whose `self` the current code uses.
    method: Option<Method>,
    /// Locals that this function built, by their type.
    built: BTreeMap<String, String>,
    /// Methods that code outside of the checked files cannot call, with their
    /// number of arguments.
    private: BTreeMap<Method, usize>,
    /// Calls that return their error while the object goes out of scope. A
    /// call on `self` depends on what happens to the object of the caller.
    dropped: BTreeMap<Method, Vec<Option<Method>>>,
    /// Every other call. The type of its object is unknown.
    kept: BTreeSet<(String, Option<usize>)>,
}

pub(in crate::lint::domain) fn methods<'a>(
    files: impl Iterator<Item = &'a syn::File>,
    names: &Names,
) -> BTreeSet<Method> {
    let mut calls = Calls::default();
    for file in files {
        calls.visit_file(file);
    }
    let kept = |name: &str, args| {
        [None, Some(args)]
            .iter()
            .any(|args| calls.kept.contains(&(name.to_owned(), *args)))
    };
    let mut found: BTreeSet<_> = calls
        .private
        .iter()
        .filter(|(method, args)| {
            calls.dropped.contains_key(*method)
                && !kept(&method.1, **args)
                && names.owns_its_data(&method.0)
        })
        .map(|(method, _)| method.clone())
        .collect();
    loop {
        let known = found.clone();
        found.retain(|method| {
            calls.dropped[method]
                .iter()
                .flatten()
                .all(|caller| known.contains(caller))
        });
        if found.len() == known.len() {
            return found;
        }
    }
}

impl Calls {
    fn function(&mut self, sig: &Signature, body: &Block) {
        let built = std::mem::take(&mut self.built);
        let method = self.method.take();
        if let (Some(owner), Some(receiver)) = (&self.owner, sig.receiver()) {
            if receiver.reference.is_some() {
                self.method = Some((owner.clone(), sig.ident.to_string()));
            } else {
                // The caller gave the object away.
                self.built.insert("self".into(), owner.clone());
            }
        }
        for stmt in &body.stmts {
            match stmt {
                // Only the last statement can be a call without a semicolon.
                Stmt::Expr(expr, None) => self.returned(expr),
                _ => self.visit_stmt(stmt),
            }
        }
        self.built = built;
        self.method = method;
    }

    /// The error of this expression leaves the function.
    fn returned(&mut self, expr: &Expr) {
        match unparen(expr) {
            Expr::Await(e) => self.returned(&e.base),
            Expr::MethodCall(call) => {
                let name = call.method.to_string();
                let object = match unparen(&call.receiver) {
                    Expr::Path(p) => p.path.get_ident().map(ToString::to_string),
                    _ => None,
                };
                let dropped = object.and_then(|object| match self.built.get(&object) {
                    Some(owner) => Some((owner.clone(), None)),
                    None if object == "self" => self
                        .method
                        .clone()
                        .map(|caller| (caller.0.clone(), Some(caller))),
                    None => None,
                });
                if let Some((owner, caller)) = dropped {
                    self.dropped.entry((owner, name)).or_default().push(caller);
                } else if matches!(name.as_str(), "map_err" | "context" | "with_context") {
                    self.returned(&call.receiver);
                } else {
                    return self.visit_expr_method_call(call);
                }
                for arg in &call.args {
                    self.visit_expr(arg);
                }
            }
            expr => self.visit_expr(expr),
        }
    }

    /// The type of a value that starts here instead of being loaded or borrowed.
    fn built(&self, expr: &Expr) -> Option<String> {
        let owner = match unparen(expr) {
            Expr::Try(e) => return self.built(&e.expr),
            Expr::Await(e) => return self.built(&e.base),
            Expr::Struct(e) => e.path.segments.last()?.ident.to_string(),
            Expr::Call(call) => {
                let Expr::Path(function) = unparen(&call.func) else {
                    return None;
                };
                let mut parts = function.path.segments.iter().rev();
                let name = &parts.next()?.ident;
                if name != "new" && name != "default" {
                    return None;
                }
                parts.next()?.ident.to_string()
            }
            _ => return None,
        };
        if owner == "Self" {
            self.owner.clone()
        } else {
            Some(owner)
        }
    }

    /// An error in here can stop before the object goes out of scope.
    fn enclosed(&mut self, visit: impl FnOnce(&mut Self)) {
        let built = std::mem::take(&mut self.built);
        let method = self.method.take();
        visit(self);
        self.built = built;
        self.method = method;
    }

    /// Macro input has no syntax tree, so the object of a call in it is unknown.
    fn tokens(&mut self, tokens: TokenStream) {
        let mut name: Option<String> = None;
        for token in tokens {
            if let TokenTree::Group(group) = &token {
                if let Some(name) = name.take()
                    && group.delimiter() == Delimiter::Parenthesis
                {
                    let args = Punctuated::<Expr, Token![,]>::parse_terminated
                        .parse2(group.stream())
                        .ok()
                        .map(|args| args.len());
                    // Order::pay(&mut order) has its object among the arguments.
                    self.kept
                        .insert((name.clone(), args.map(|n| n.saturating_sub(1))));
                    self.kept.insert((name, args));
                }
                self.tokens(group.stream());
            }
            name = match token {
                TokenTree::Ident(ident) => Some(ident.to_string()),
                _ => None,
            };
        }
    }
}

impl<'ast> Visit<'ast> for Calls {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if production(&item.attrs) {
            let owner = self.owner.take();
            self.function(&item.sig, &item.block);
            self.owner = owner;
        }
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if !production(&item.attrs) {
            return;
        }
        let outer = std::mem::replace(&mut self.owner, type_name(&item.self_ty));
        for member in &item.items {
            let syn::ImplItem::Fn(f) = member else {
                continue;
            };
            if !production(&f.attrs) {
                continue;
            }
            // A trait method can be called without its type being named.
            if item.trait_.is_none()
                && !matches!(f.vis, Visibility::Public(_))
                && let Some(owner) = &self.owner
            {
                let method = (owner.clone(), f.sig.ident.to_string());
                let args = f.sig.inputs.len() - usize::from(f.sig.receiver().is_some());
                self.private.insert(method, args);
            }
            self.function(&f.sig, &f.block);
        }
        self.owner = outer;
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if production(&item.attrs)
            && let Some(body) = &item.default
        {
            self.function(&item.sig, body);
        }
    }

    fn visit_block(&mut self, block: &'ast Block) {
        let built = self.built.clone();
        visit::visit_block(self, block);
        self.built = built;
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        visit::visit_local(self, local);
        let owner = local.init.as_ref().and_then(|init| self.built(&init.expr));
        if let (Pat::Ident(name), Some(owner)) = (&local.pat, owner) {
            self.built.insert(name.ident.to_string(), owner);
        }
    }

    // Every pattern hides an earlier local with the same name.
    fn visit_pat_ident(&mut self, name: &'ast syn::PatIdent) {
        self.built.remove(&name.ident.to_string());
        visit::visit_pat_ident(self, name);
    }

    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        visit::visit_expr_assign(self, assign);
        if let Expr::Path(p) = unparen(&assign.left)
            && let Some(name) = p.path.get_ident()
        {
            self.built.remove(&name.to_string());
        }
    }

    fn visit_expr_try(&mut self, node: &'ast syn::ExprTry) {
        self.returned(&node.expr);
    }

    fn visit_expr_return(&mut self, node: &'ast syn::ExprReturn) {
        if let Some(expr) = &node.expr {
            self.returned(expr);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.kept
            .insert((call.method.to_string(), Some(call.args.len())));
        visit::visit_expr_method_call(self, call);
    }

    // Order::pay(&mut order) and a method passed as a value.
    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let mut parts = node.path.segments.iter().rev();
        // Modules are lowercase and contain functions instead of methods.
        if let (Some(name), Some(owner)) = (parts.next(), parts.next())
            && owner.ident.to_string().starts_with(char::is_uppercase)
        {
            self.kept.insert((name.ident.to_string(), None));
        }
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.enclosed(|calls| visit::visit_expr_closure(calls, node));
    }

    fn visit_expr_async(&mut self, node: &'ast syn::ExprAsync) {
        self.enclosed(|calls| visit::visit_expr_async(calls, node));
    }

    fn visit_expr_try_block(&mut self, node: &'ast syn::ExprTryBlock) {
        self.enclosed(|calls| visit::visit_expr_try_block(calls, node));
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.tokens(mac.tokens.clone());
    }
}
