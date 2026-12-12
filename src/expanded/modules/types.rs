use super::{Kind, Scope, Search};
use crate::expanded::scalar::scalar_type;
use std::collections::BTreeMap;
use syn::{GenericArgument, GenericParam, Item, Path, PathArguments, Type, Visibility};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Argument {
    Type(String),
    Integer(i128),
    Bool(bool),
    Lifetime,
}

type Bindings = BTreeMap<String, Argument>;

#[derive(Clone, Copy)]
pub(in crate::expanded) enum CallSite<'a> {
    Selected,
    Function,
    Method(&'a syn::ItemImpl, &'a str),
}

pub(in crate::expanded) enum CallArgument {
    Type(String),
    Constant { value: String, operand: String },
}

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
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => {
            let syn::Expr::Lit(lit) = &*u.expr else {
                return None;
            };
            let syn::Lit::Int(n) = &lit.lit else {
                return None;
            };
            Some(Argument::Integer(
                n.base10_parse::<i128>().ok()?.checked_neg()?,
            ))
        }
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

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Projection {
    contract: String,
    receiver: String,
    arguments: Vec<Argument>,
}

struct Selected<'a> {
    scope: Scope<'a>,
    item: &'a syn::ItemImpl,
    bindings: Bindings,
}

impl Selected<'_> {
    fn associated(
        &self,
        name: &syn::Ident,
        args: &[Argument],
        search: &mut Search,
    ) -> Option<String> {
        let mut members = self.item.items.iter().filter_map(|member| match member {
            syn::ImplItem::Type(t) if t.ident == *name => Some(t),
            _ => None,
        });
        let member = members.next()?;
        if members.next().is_some() {
            return None;
        }
        let local = self
            .scope
            .bind(&member.generics, args, self.bindings.clone(), search)?;
        self.scope.concrete(&member.ty, &local, search)
    }
}

pub(in crate::expanded) struct Record<'a> {
    pub item: &'a syn::ItemStruct,
    pub public: bool,
    scope: Scope<'a>,
    bindings: Bindings,
}

impl Record<'_> {
    pub fn field_type(&self, field: &syn::Field) -> Option<String> {
        self.scope
            .concrete(&field.ty, &self.bindings, &mut Search::new())
    }
}

impl<'a> Scope<'a> {
    pub fn record(root: &'a [Item], ty: &str) -> Option<Record<'a>> {
        let base = ty.split_once('<').map_or(ty, |(base, _)| base);
        let (module, name) = base.rsplit_once("::").unwrap_or(("", base));
        let scope = Self::find(root, module)?;
        let item = scope.items.iter().find_map(|item| match item {
            Item::Struct(s) if s.ident == name => Some(s),
            _ => None,
        })?;
        let mut search = Search::new();
        let args = if base == ty {
            vec![]
        } else {
            let path = syn::parse_str::<Path>(ty).ok()?;
            Self::find(root, "")?.values(
                &path.segments.last()?.arguments,
                &Bindings::new(),
                &mut search,
            )?
        };
        let (canonical, bindings) = scope.specialize(base, item, &args, &mut search)?;
        if canonical != ty {
            return None;
        }
        Some(Record {
            item,
            public: scope.public,
            scope,
            bindings,
        })
    }

    fn specialize(
        &self,
        base: &str,
        item: &syn::ItemStruct,
        args: &[Argument],
        search: &mut Search,
    ) -> Option<(String, Bindings)> {
        let mut bindings = self.bind(&item.generics, args, Bindings::new(), search)?;
        let mut params = Vec::new();
        let mut required = 0;
        for param in &item.generics.params {
            let (name, default) = match param {
                GenericParam::Type(t) => (
                    t.ident.to_string(),
                    t.default
                        .as_ref()
                        .and_then(|ty| self.concrete(ty, &bindings, search))
                        .map(Argument::Type),
                ),
                GenericParam::Const(c) => (
                    c.ident.to_string(),
                    c.default
                        .as_ref()
                        .and_then(|expr| constant(expr, &bindings)),
                ),
                GenericParam::Lifetime(_) => continue,
            };
            let value = bindings.get(&name)?;
            if Some(value) != default.as_ref() {
                required = params.len() + 1;
            }
            params.push(match value {
                Argument::Type(ty) => ty.clone(),
                Argument::Bool(b) => b.to_string(),
                Argument::Integer(i) => i.to_string(),
                Argument::Lifetime => return None,
            });
        }
        params.truncate(required);
        let ty = if params.is_empty() {
            base.to_owned()
        } else {
            format!("{base}<{}>", params.join(", "))
        };
        bindings.insert("Self".into(), Argument::Type(ty.clone()));
        self.check_bounds(&item.generics, &bindings, search)?;
        Some((ty, bindings))
    }

    pub fn qualify(&self, path: &Path) -> Option<String> {
        self.named(path, &Bindings::new(), &mut Search::new())
    }

    #[cfg(test)]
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
        if let Some(record) = scope.items.iter().find_map(|item| match item {
            Item::Struct(s) if s.ident == name => Some(s),
            _ => None,
        }) {
            return scope
                .specialize(&target, record, &args, search)
                .map(|(ty, _)| ty);
        }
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
        if self.path_target(path, search)? != query.contract {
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
                GenericParam::Type(_) | GenericParam::Const(_) => (),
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
        self.check_bounds(&item.generics, &bindings, search)?;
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
        self.select(&query, search)?
            .associated(&associated.ident, &args, search)
    }

    pub fn call_types(
        &self,
        site: CallSite,
        signature: &syn::Signature,
        supplied: &PathArguments,
    ) -> Option<BTreeMap<String, CallArgument>> {
        let mut search = Search::new();
        let root = Self::find(self.root, "")?;
        let mut bindings = Bindings::new();
        if let CallSite::Method(item, ty) = site {
            bindings.insert("Self".into(), Argument::Type(ty.into()));
            if !item.generics.params.is_empty() {
                let Type::Path(pattern) = &*item.self_ty else {
                    return None;
                };
                let concrete = syn::parse_str::<Path>(ty).ok()?;
                let patterns = arguments(&pattern.path.segments.last()?.arguments)?;
                let values = root.values(
                    &concrete.segments.last()?.arguments,
                    &Bindings::new(),
                    &mut search,
                )?;
                for param in &item.generics.params {
                    let name = match param {
                        GenericParam::Type(t) => t.ident.to_string(),
                        GenericParam::Const(c) => c.ident.to_string(),
                        _ => return None,
                    };
                    let value = if pattern.path.is_ident(name.as_str()) {
                        Argument::Type(ty.into())
                    } else {
                        let (index, _) = patterns.iter().enumerate().find(|(_, arg)|
                            matches!(arg, GenericArgument::Type(p) if ident(p).as_ref() == Some(&name)))?;
                        values.get(index)?.clone()
                    };
                    bindings.insert(parameter(param, &value)?, value);
                }
            }
            if self.concrete(&item.self_ty, &bindings, &mut search)? != ty {
                return None;
            }
            self.check_bounds(&item.generics, &bindings, &mut search)?;
        }
        let args = root.values(supplied, &Bindings::new(), &mut search)?;
        let mut bindings = self.bind(&signature.generics, &args, bindings, &mut search)?;
        if !matches!(site, CallSite::Selected) {
            self.check_bounds(&signature.generics, &bindings, &mut search)?;
        }
        let mut result = BTreeMap::new();
        let owner = match site {
            CallSite::Method(item, _) => Some(item),
            _ => None,
        };
        let params = owner
            .into_iter()
            .flat_map(|i| &i.generics.params)
            .chain(&signature.generics.params);
        for param in params {
            let (name, arg) = match param {
                GenericParam::Type(t) => {
                    let name = t.ident.to_string();
                    let Argument::Type(ty) = bindings.remove(&name)? else {
                        return None;
                    };
                    (name, CallArgument::Type(ty))
                }
                GenericParam::Const(c) => {
                    let name = c.ident.to_string();
                    let kind = ident(&c.ty)?;
                    let (value, operand) = match bindings.remove(&name)? {
                        Argument::Bool(b) if kind == "bool" => (b.to_string(), b.to_string()),
                        Argument::Integer(n)
                            if kind == "usize" || (kind != "bool" && scalar_type(&kind)) =>
                        {
                            (n.to_string(), format!("{n}_{kind}"))
                        }
                        _ => return None,
                    };
                    (name, CallArgument::Constant { value, operand })
                }
                _ => return None,
            };
            result.insert(name, arg);
        }
        Some(result)
    }

    fn check_bounds(
        &self,
        generics: &syn::Generics,
        bindings: &Bindings,
        search: &mut Search,
    ) -> Option<()> {
        for param in generics.type_params() {
            let Argument::Type(receiver) = bindings.get(&param.ident.to_string())? else {
                return None;
            };
            for bound in &param.bounds {
                self.check_bound(receiver, bound, bindings, search)?;
            }
        }
        if let Some(clause) = &generics.where_clause {
            for predicate in &clause.predicates {
                let syn::WherePredicate::Type(predicate) = predicate else {
                    return None;
                };
                if predicate.lifetimes.is_some() {
                    return None;
                }
                let receiver = self.concrete(&predicate.bounded_ty, bindings, search)?;
                for bound in &predicate.bounds {
                    self.check_bound(&receiver, bound, bindings, search)?;
                }
            }
        }
        Some(())
    }

    fn check_bound(
        &self,
        receiver: &str,
        bound: &syn::TypeParamBound,
        bindings: &Bindings,
        search: &mut Search,
    ) -> Option<()> {
        let syn::TypeParamBound::Trait(bound) = bound else {
            return None;
        };
        if bound.lifetimes.is_some() || !matches!(bound.modifier, syn::TraitBoundModifier::None) {
            return None;
        }
        let contract = self.path_target(&bound.path, search);
        if contract.is_none() && bound.path.is_ident("Copy") && scalar_type(receiver) {
            return Some(());
        }
        let mut query = Projection {
            contract: contract?,
            receiver: receiver.to_owned(),
            arguments: Vec::new(),
        };
        let mut constraints = Vec::new();
        for arg in arguments(&bound.path.segments.last()?.arguments)? {
            if let GenericArgument::AssocType(constraint) = arg {
                constraints.push(constraint);
            } else {
                query.arguments.push(self.argument(arg, bindings, search)?);
            }
        }
        let selected = self.select(&query, search)?;
        for constraint in constraints {
            let args = match &constraint.generics {
                None => vec![],
                Some(list) => list
                    .args
                    .iter()
                    .map(|arg| self.argument(arg, bindings, search))
                    .collect::<Option<Vec<_>>>()?,
            };
            if selected.associated(&constraint.ident, &args, search)?
                != self.concrete(&constraint.ty, bindings, search)?
            {
                return None;
            }
        }
        Some(())
    }

    fn select(&self, query: &Projection, search: &mut Search) -> Option<Selected<'a>> {
        if search.depth >= 32 || search.obligations.contains(query) {
            return None;
        }
        search.remaining = search.remaining.checked_sub(1)?;
        search.depth += 1;
        search.obligations.push(query.clone());
        let result = self.find_impl(query, search);
        search.obligations.pop();
        search.depth -= 1;
        result
    }

    fn find_impl(&self, query: &Projection, search: &mut Search) -> Option<Selected<'a>> {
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
                let Some(bindings) = scope.implementation(i, query, search) else {
                    continue;
                };
                if found.is_some() {
                    return None;
                }
                found = Some(Selected {
                    scope: scope.clone(),
                    item: i,
                    bindings,
                });
            }
        }
        found
    }
}
