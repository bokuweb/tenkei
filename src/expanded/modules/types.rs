use super::{Kind, Scope, Search};
use crate::expanded::scalar::scalar_type;
use std::collections::BTreeMap;
use syn::{GenericArgument, GenericParam, Item, Path, PathArguments, Type, Visibility};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Argument {
    Type(String),
    Integer(u128),
    Bool(bool),
    Lifetime,
}

type Bindings = BTreeMap<String, Argument>;

fn arguments(args: &PathArguments) -> Option<Vec<&GenericArgument>> {
    match args {
        PathArguments::None => Some(vec![]),
        PathArguments::AngleBracketed(list) => Some(list.args.iter().collect()),
        PathArguments::Parenthesized(_) => None,
    }
}

fn constant(expr: &syn::Expr, bindings: &Bindings) -> Option<Argument> {
    match expr {
        syn::Expr::Lit(lit) => match &lit.lit {
            syn::Lit::Int(value) => Some(Argument::Integer(value.base10_parse().ok()?)),
            syn::Lit::Bool(value) => Some(Argument::Bool(value.value)),
            _ => None,
        },
        syn::Expr::Path(p) if p.qself.is_none() => {
            bindings.get(&p.path.get_ident()?.to_string()).cloned()
        }
        _ => None,
    }
}

fn ident(ty: &Type) -> Option<String> {
    let Type::Path(path) = ty else { return None };
    if path.qself.is_some() {
        return None;
    }
    Some(path.path.get_ident()?.to_string())
}

fn parameter(param: &GenericParam, value: &Argument) -> Option<String> {
    match (param, value) {
        (GenericParam::Type(t), Argument::Type(_)) => Some(t.ident.to_string()),
        (GenericParam::Const(c), Argument::Integer(_) | Argument::Bool(_)) => {
            Some(c.ident.to_string())
        }
        (GenericParam::Lifetime(l), Argument::Lifetime) => Some(l.lifetime.to_string()),
        _ => None,
    }
}

struct Projection {
    contract: String,
    receiver: String,
    arguments: Vec<Argument>,
}

impl Scope<'_> {
    pub fn qualify(&self, path: &Path) -> Option<String> {
        self.named(path, &Bindings::new(), &mut Search::new())
    }

    pub fn type_name(&self, ty: &syn::Type) -> Option<String> {
        self.concrete(ty, &Bindings::new(), &mut Search::new())
    }

    fn concrete(&self, ty: &syn::Type, bindings: &Bindings, search: &mut Search) -> Option<String> {
        if search.depth >= 48 {
            return None;
        }
        search.remaining = search.remaining.checked_sub(1)?;
        search.depth += 1;
        let result = match ty {
            syn::Type::Path(path) => match &path.qself {
                None => self.named(&path.path, bindings, search),
                Some(q) => self.projection(q, &path.path, bindings, search),
            },
            syn::Type::Paren(p) => self.concrete(&p.elem, bindings, search),
            syn::Type::Group(g) => self.concrete(&g.elem, bindings, search),
            _ => None,
        };
        search.depth -= 1;
        result
    }

    fn argument(
        &self,
        arg: &GenericArgument,
        bindings: &Bindings,
        search: &mut Search,
    ) -> Option<Argument> {
        match arg {
            GenericArgument::Type(ty) => {
                if let Some(name) = ident(ty)
                    && let Some(value) = bindings.get(&name)
                {
                    return Some(value.clone());
                }
                self.concrete(ty, bindings, search).map(Argument::Type)
            }
            GenericArgument::Const(expr) => constant(expr, bindings),
            GenericArgument::Lifetime(_) => Some(Argument::Lifetime),
            _ => None,
        }
    }

    fn path_target(&self, path: &Path, search: &mut Search) -> Option<String> {
        if path.leading_colon.is_some() {
            return None;
        }
        let mut parts = Vec::new();
        for segment in &path.segments {
            parts.push(segment.ident.to_string());
            if parts.len() < path.segments.len() && !segment.arguments.is_none() {
                return None;
            }
        }
        self.resolve(&parts, search, Kind::Type, false).ok()?
    }

    fn values(
        &self,
        args: &PathArguments,
        bindings: &Bindings,
        search: &mut Search,
    ) -> Option<Vec<Argument>> {
        arguments(args)?
            .into_iter()
            .map(|arg| self.argument(arg, bindings, search))
            .collect()
    }

    fn named(&self, path: &Path, bindings: &Bindings, search: &mut Search) -> Option<String> {
        if let Some(ident) = path.get_ident() {
            let name = ident.to_string();
            if let Some(value) = bindings.get(&name) {
                let Argument::Type(ty) = value else {
                    return None;
                };
                return Some(ty.clone());
            }
            if scalar_type(&name) {
                return Some(name);
            }
        }
        let target = self.path_target(path, search)?;
        let args = self.values(&path.segments.last()?.arguments, bindings, search)?;
        self.expand(target, args, search)
    }

    fn bind(
        &self,
        params: &syn::Generics,
        args: &[Argument],
        mut bindings: Bindings,
        search: &mut Search,
    ) -> Option<Bindings> {
        let mut args = args.iter().peekable();
        for param in &params.params {
            let value = match (param, args.peek()) {
                (GenericParam::Lifetime(_), next) if !matches!(next, Some(Argument::Lifetime)) => {
                    Argument::Lifetime
                }
                (_, Some(_)) => args.next()?.clone(),
                (GenericParam::Type(t), None) => {
                    Argument::Type(self.concrete(t.default.as_ref()?, &bindings, search)?)
                }
                (GenericParam::Const(c), None) => constant(c.default.as_ref()?, &bindings)?,
                _ => return None,
            };
            bindings.insert(parameter(param, &value)?, value);
        }
        args.next().is_none().then_some(bindings)
    }

    pub(super) fn expand(
        &self,
        target: String,
        args: Vec<Argument>,
        search: &mut Search,
    ) -> Option<String> {
        let (module, name) = target.rsplit_once("::").unwrap_or(("", &target));
        let scope = Self::find(self.root, module)?;
        let alias = scope.items.iter().find_map(|item| match item {
            Item::Type(t) if t.ident == name => Some(t),
            _ => None,
        });
        let Some(alias) = alias else {
            return args.is_empty().then_some(target);
        };
        let bindings = scope.bind(&alias.generics, &args, Bindings::new(), search)?;
        scope.concrete(&alias.ty, &bindings, search)
    }

    fn implementation(
        &self,
        item: &syn::ItemImpl,
        query: &Projection,
        search: &mut Search,
    ) -> Option<Bindings> {
        let (None, path, _) = item.trait_.as_ref()? else {
            return None;
        };
        if item.generics.where_clause.is_some() || self.path_target(path, search)? != query.contract
        {
            return None;
        }
        let patterns = arguments(&path.segments.last()?.arguments)?;
        if patterns.len() != query.arguments.len() {
            return None;
        }
        let receiver = Argument::Type(query.receiver.clone());
        let mut bindings = Bindings::from([("Self".into(), receiver.clone())]);
        for param in &item.generics.params {
            match param {
                GenericParam::Type(t) if t.bounds.is_empty() => (),
                GenericParam::Const(_) => (),
                _ => return None,
            }
            let value = std::iter::once((ident(&item.self_ty), &receiver))
                .chain(patterns.iter().zip(&query.arguments).map(|(arg, value)| {
                    let name = match arg {
                        GenericArgument::Type(ty) => ident(ty),
                        _ => None,
                    };
                    (name, value)
                }))
                .find_map(|(name, value)| {
                    (name.as_ref()? == &parameter(param, value)?).then_some(value)
                })?;
            bindings.insert(parameter(param, value)?, value.clone());
        }
        if self.concrete(&item.self_ty, &bindings, search)? != query.receiver
            || self.values(&path.segments.last()?.arguments, &bindings, search)? != query.arguments
        {
            return None;
        }
        Some(bindings)
    }

    fn projection(
        &self,
        q: &syn::QSelf,
        path: &Path,
        bindings: &Bindings,
        search: &mut Search,
    ) -> Option<String> {
        if q.as_token.is_none() || q.position + 1 != path.segments.len() {
            return None;
        }
        let mut trait_path = path.clone();
        let associated = trait_path.segments.pop()?.into_value();
        trait_path.segments.pop_punct();
        let query = Projection {
            contract: self.path_target(&trait_path, search)?,
            receiver: self.concrete(&q.ty, bindings, search)?,
            arguments: self.values(&trait_path.segments.last()?.arguments, bindings, search)?,
        };
        let args = self.values(&associated.arguments, bindings, search)?;
        let mut modules = vec![Self::find(self.root, "")?];
        let mut found = None;
        while let Some(scope) = modules.pop() {
            for item in scope.items {
                if let Item::Mod(m) = item
                    && let Some((_, items)) = &m.content
                {
                    let mut path = scope.path.clone();
                    path.push(m.ident.to_string());
                    modules.push(Self {
                        root: self.root,
                        items,
                        path,
                        public: scope.public && matches!(m.vis, Visibility::Public(_)),
                    });
                }
                let Item::Impl(i) = item else { continue };
                for member in &i.items {
                    let syn::ImplItem::Type(t) = member else {
                        continue;
                    };
                    if t.ident != associated.ident {
                        continue;
                    }
                    let Some(local) = scope.implementation(i, &query, search) else {
                        continue;
                    };
                    if found.is_some() {
                        return None;
                    }
                    let local = scope.bind(&t.generics, &args, local, search)?;
                    found = Some(scope.concrete(&t.ty, &local, search)?);
                }
            }
        }
        found
    }
}
